//! File system lookups for highlighting and suggestions, done in the background.
//!
//! Highlighting and autosuggestions run on every key press, and used to ask the
//! file system directly: does this command exist on `PATH`, does this argument
//! name a file, what's in this directory. That's quick on a local disk, but on
//! slow ones (WSL looking into Windows through `/mnt/c`, network shares) every
//! key press waited for it, so typing lagged.
//!
//! Now they ask an [`FsCache`]: it answers from what it knows and, for anything
//! it doesn't, returns [`None`] and looks it up on a worker thread, then asks
//! reedline to paint the line again with the answer. Typing never waits; a
//! color or suggestion may show up a moment later instead.
//!
//! Answers are kept for the rest of the session, but each prompt marks them
//! stale ([`FsCache::invalidate`]), since the last command may have changed
//! the file system. A stale answer is still given while it's looked up again,
//! so the line doesn't flicker.

use crate::completion::menu::RepaintSlot;
use brush_core::sys::fs::PathExt as _;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// Worker threads; more than one, so a slow directory doesn't hold up the rest.
const WORKERS: usize = 2;
/// Lookups waiting at most; the oldest are dropped first (whoever still needs
/// them asks again at the next paint).
const MAX_QUEUED: usize = 256;
/// Answers kept at most; beyond that, the cache starts over.
const MAX_ENTRIES: usize = 10_000;

/// What a path is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Meta {
	/// Exists (a dangling symlink counts).
	pub exists: bool,
	/// A directory, or a symlink to one.
	pub is_dir: bool,
	/// A file that can be run (on Windows, also with a `PATHEXT` extension added).
	pub executable: bool,
}

/// A directory entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
	pub name: String,
	/// A directory, or a symlink to one.
	pub is_dir: bool,
}

/// A directory's entries; empty if it can't be read.
pub type Listing = Arc<Vec<DirEntry>>;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
	/// Whether a command name is found on `PATH`.
	Command(String),
	Meta(PathBuf),
	List(PathBuf),
}

#[derive(Clone)]
enum Value {
	Command(bool),
	Meta(Meta),
	List(Listing),
}

struct Entry {
	value: Value,
	/// The [`State::generation`] it was looked up in; older ones are stale.
	generation: u64,
}

#[derive(Default)]
struct State {
	entries: HashMap<Key, Entry>,
	/// Newest last; workers take the newest first, since that's what was just typed.
	queue: VecDeque<Key>,
	/// Queued or being looked up.
	pending: HashSet<Key>,
	generation: u64,
	/// `PATH`, for [`Key::Command`].
	path: Arc<Vec<PathBuf>>,
	workers_started: bool,
}

struct Inner {
	state: Mutex<State>,
	wake: Condvar,
	repaint: RepaintSlot,
	/// Looks everything up on the calling thread (for tests).
	blocking: bool,
}

/// Cheap to clone; clones share the cache.
#[derive(Clone)]
pub struct FsCache {
	inner: Arc<Inner>,
}

impl Default for FsCache {
	fn default() -> Self {
		Self::new(RepaintSlot::default())
	}
}

impl FsCache {
	/// `repaint` is told when an answer arrives.
	pub fn new(repaint: RepaintSlot) -> Self {
		Self::build(repaint, false)
	}

	/// A cache that looks everything up right away, on the calling thread.
	#[cfg(test)]
	pub fn blocking() -> Self {
		Self::build(RepaintSlot::default(), true)
	}

	fn build(repaint: RepaintSlot, blocking: bool) -> Self {
		Self {
			inner: Arc::new(Inner {
				state: Mutex::new(State::default()),
				wake: Condvar::new(),
				repaint,
				blocking,
			}),
		}
	}

	/// Marks every answer stale, and sets the `PATH` commands are looked up in.
	/// Called before each prompt.
	pub fn invalidate(&self, path: Vec<PathBuf>) {
		let mut state = self.lock();
		state.generation += 1;
		if *state.path != path {
			state.path = Arc::new(path);
			state.entries.retain(|key, _| !matches!(key, Key::Command(_)));
		}
	}

	/// Whether `name` is a program on `PATH`; `None` until known.
	pub fn command(&self, name: &str) -> Option<bool> {
		match self.get(Key::Command(name.to_owned()))? {
			Value::Command(found) => Some(found),
			_ => None,
		}
	}

	/// What `path` is; `None` until known.
	pub fn meta(&self, path: &Path) -> Option<Meta> {
		match self.get(Key::Meta(path.to_path_buf()))? {
			Value::Meta(meta) => Some(meta),
			_ => None,
		}
	}

	/// The entries of directory `dir`; `None` until known.
	pub fn list(&self, dir: &Path) -> Option<Listing> {
		match self.get(Key::List(dir.to_path_buf()))? {
			Value::List(listing) => Some(listing),
			_ => None,
		}
	}

	fn lock(&self) -> MutexGuard<'_, State> {
		self.inner.state.lock().unwrap_or_else(|e| e.into_inner())
	}

	/// The answer for `key` if there is one (possibly stale); asks for a fresh
	/// one if there isn't, or it's stale.
	fn get(&self, key: Key) -> Option<Value> {
		if self.inner.blocking {
			let path = Arc::clone(&self.lock().path);
			return Some(look_up(&key, &path));
		}
		let mut state = self.lock();
		let (value, fresh) = match state.entries.get(&key) {
			Some(entry) => (Some(entry.value.clone()), entry.generation == state.generation),
			None => (None, false),
		};
		if !fresh && state.pending.insert(key.clone()) {
			state.queue.push_back(key);
			if state.queue.len() > MAX_QUEUED
				&& let Some(dropped) = state.queue.pop_front()
			{
				state.pending.remove(&dropped);
			}
			if !state.workers_started {
				state.workers_started = true;
				self.start_workers();
			}
			self.inner.wake.notify_one();
		}
		value
	}

	fn start_workers(&self) {
		for i in 0..WORKERS {
			let inner = Arc::clone(&self.inner);
			// If spawning fails, lookups just stay unanswered.
			let _ = std::thread::Builder::new()
				.name(format!("krsh-fs-{i}"))
				.spawn(move || work(&inner));
		}
	}
}

fn work(inner: &Inner) {
	loop {
		let (key, path, generation) = {
			let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
			loop {
				if let Some(key) = state.queue.pop_back() {
					break (key, Arc::clone(&state.path), state.generation);
				}
				state = inner.wake.wait(state).unwrap_or_else(|e| e.into_inner());
			}
		};
		let value = look_up(&key, &path);
		let changed = {
			let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
			state.pending.remove(&key);
			if matches!(key, Key::Command(_)) && !Arc::ptr_eq(&path, &state.path) {
				continue; // looked up in an old PATH
			}
			if state.entries.len() >= MAX_ENTRIES {
				state.entries.clear();
			}
			let old = state.entries.insert(
				key,
				Entry {
					value: value.clone(),
					generation,
				},
			);
			old.is_none_or(|old| !same(&old.value, &value))
		};
		// A stale answer that still holds needs no repaint.
		if changed && let Some(signal) = inner.repaint.get() {
			signal.request_repaint();
		}
	}
}

fn same(a: &Value, b: &Value) -> bool {
	match (a, b) {
		(Value::Command(a), Value::Command(b)) => a == b,
		(Value::Meta(a), Value::Meta(b)) => a == b,
		(Value::List(a), Value::List(b)) => a == b,
		_ => false,
	}
}

fn look_up(key: &Key, path: &[PathBuf]) -> Value {
	match key {
		Key::Command(name) => Value::Command(
			brush_core::pathsearch::search_for_executable(path.iter(), name)
				.next()
				.is_some(),
		),
		Key::Meta(p) => {
			let exists = p.symlink_metadata().is_ok();
			let is_dir = exists && p.is_dir(); // follows symlinks
			Value::Meta(Meta {
				exists,
				is_dir,
				executable: !is_dir && p.executable(),
			})
		}
		Key::List(dir) => Value::List(Arc::new(list(dir))),
	}
}

fn list(dir: &Path) -> Vec<DirEntry> {
	let Ok(entries) = std::fs::read_dir(dir) else {
		return Vec::new();
	};
	entries
		.flatten()
		.map(|entry| {
			// The file type usually comes with the listing; only symlinks need another look.
			let is_dir = match entry.file_type() {
				Ok(t) if t.is_symlink() => entry.path().is_dir(),
				Ok(t) => t.is_dir(),
				Err(_) => entry.path().is_dir(),
			};
			DirEntry {
				name: entry.file_name().to_string_lossy().into_owned(),
				is_dir,
			}
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::time::{Duration, Instant};

	fn wait_for<T>(mut f: impl FnMut() -> Option<T>) -> T {
		let start = Instant::now();
		loop {
			if let Some(v) = f() {
				return v;
			}
			assert!(start.elapsed() < Duration::from_secs(10), "lookup never finished");
			std::thread::sleep(Duration::from_millis(5));
		}
	}

	#[test]
	fn answers_in_the_background() {
		let tmp = std::env::temp_dir().join(format!("krsh-fscache-{}", std::process::id()));
		std::fs::create_dir_all(tmp.join("sub")).unwrap();
		std::fs::write(tmp.join("file"), "").unwrap();

		let cache = FsCache::default();
		let meta = wait_for(|| cache.meta(&tmp.join("sub")));
		assert!(meta.exists && meta.is_dir);
		let meta = wait_for(|| cache.meta(&tmp.join("missing")));
		assert!(!meta.exists);
		let mut names: Vec<_> = wait_for(|| cache.list(&tmp))
			.iter()
			.map(|e| (e.name.clone(), e.is_dir))
			.collect();
		names.sort();
		assert_eq!(names, [("file".to_owned(), false), ("sub".to_owned(), true)]);

		// Stale answers are still given, then refreshed.
		std::fs::remove_dir(tmp.join("sub")).unwrap();
		cache.invalidate(Vec::new());
		assert!(cache.meta(&tmp.join("sub")).is_some_and(|m| m.exists));
		wait_for(|| cache.meta(&tmp.join("sub")).filter(|m| !m.exists));

		std::fs::remove_dir_all(&tmp).unwrap();
	}

	#[test]
	fn finds_commands_on_path() {
		let path: Vec<PathBuf> = std::env::split_paths(&std::env::var("PATH").unwrap_or_default()).collect();
		let cache = FsCache::default();
		cache.invalidate(path);
		let shell = if cfg!(windows) { "cmd" } else { "sh" };
		assert!(wait_for(|| cache.command(shell)));
		assert!(!wait_for(|| cache.command("krsh-no-such-command")));
	}
}
