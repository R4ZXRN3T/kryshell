//! The command names the shell can run: executables on `PATH` (scanned in the
//! background whenever `PATH` changes) plus builtins, functions and aliases.

use super::carapace::Carapace;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, RwLock};

pub type SharedCommands = Arc<RwLock<Commands>>;

#[derive(Default)]
pub struct Commands {
	/// The `PATH` the external commands belong to (or are being scanned for).
	path: Option<String>,
	/// Executables on `PATH`, sorted, without Windows extensions.
	external: Vec<String>,
	/// Builtins, functions and aliases, sorted.
	internal: Vec<String>,
	/// carapace, if it's on `PATH`.
	carapace: Option<Arc<Carapace>>,
}

impl Commands {
	pub fn carapace(&self) -> Option<Arc<Carapace>> {
		self.carapace.clone()
	}

	/// Every known command name starting with `prefix` (case-sensitive), unordered.
	pub fn with_prefix<'a, 'p>(&'a self, prefix: &'p str) -> impl Iterator<Item = &'a str> + use<'a, 'p> {
		[&self.external, &self.internal].into_iter().flat_map(move |names| {
			let start = names.partition_point(|n| n.as_str() < prefix);
			names[start..]
				.iter()
				.take_while(move |n| n.starts_with(prefix))
				.map(String::as_str)
		})
	}

	/// Every known command name.
	pub fn all(&self) -> impl Iterator<Item = &str> {
		self.external.iter().chain(&self.internal).map(String::as_str)
	}

	/// The command `prefix` most likely becomes: the most used one (per
	/// `usage`), then the shortest, then alphabetically first.
	pub fn best(&self, prefix: &str, usage: &HashMap<String, u32>) -> Option<&str> {
		self.with_prefix(prefix)
			.filter(|n| n.len() > prefix.len())
			.min_by_key(|n| (std::cmp::Reverse(usage.get(*n).copied().unwrap_or(0)), n.len(), *n))
	}

	/// Replaces the shell's own commands.
	pub fn set_internal(&mut self, names: impl IntoIterator<Item = String>) {
		let names: BTreeSet<String> = names.into_iter().collect();
		self.internal = names.into_iter().collect();
	}
}

/// Rescans `PATH` in the background if it changed since the last scan. Cheap
/// to call before every prompt.
pub fn refresh(shared: &SharedCommands, path: &str) {
	{
		let Ok(mut commands) = shared.write() else { return };
		if commands.path.as_deref() == Some(path) {
			return;
		}
		commands.path = Some(path.to_owned());
	}
	let target = Arc::clone(shared);
	let path = path.to_owned();
	let spawned = std::thread::Builder::new()
		.name("krsh-path-scan".into())
		.spawn(move || {
			let (external, carapace) = scan(&path);
			if let Ok(mut commands) = target.write()
				// A newer scan is under way otherwise.
				&& commands.path.as_deref() == Some(path.as_str())
			{
				commands.external = external;
				commands.carapace = carapace.map(Arc::new);
			}
		});
	if spawned.is_err()
		&& let Ok(mut commands) = shared.write()
	{
		commands.path = None;
	}
}

fn scan(path: &str) -> (Vec<String>, Option<Carapace>) {
	let mut names = BTreeSet::new();
	let mut carapace = None;
	for dir in std::env::split_paths(path) {
		let Ok(entries) = std::fs::read_dir(&dir) else { continue };
		for entry in entries.flatten() {
			let file_name = entry.file_name();
			let Some(file_name) = file_name.to_str() else { continue };
			let Some(name) = command_name(file_name, &entry.path()) else {
				continue;
			};
			if carapace.is_none() && name.eq_ignore_ascii_case("carapace") {
				carapace = Some(entry.path());
			}
			names.insert(name.to_owned());
		}
	}
	let carapace = carapace.and_then(Carapace::new);
	(names.into_iter().collect(), carapace)
}

/// The name a file on `PATH` is run by, if it's executable.
#[cfg(windows)]
fn command_name<'a>(file_name: &'a str, path: &Path) -> Option<&'a str> {
	let dot = file_name.rfind('.')?;
	let ext = file_name[dot..].to_ascii_uppercase();
	(dot > 0 && super::completer::executable_extensions().contains(&ext) && path.is_file()).then(|| &file_name[..dot])
}

#[cfg(not(windows))]
fn command_name<'a>(file_name: &'a str, path: &Path) -> Option<&'a str> {
	use std::os::unix::fs::PermissionsExt;
	let meta = std::fs::metadata(path).ok()?; // follows symlinks
	(meta.is_file() && meta.permissions().mode() & 0o111 != 0).then_some(file_name)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn ranks_by_usage_then_length() {
		let mut commands = Commands {
			external: vec!["cal".into(), "cargo".into(), "cat".into(), "catch".into()],
			..Default::default()
		};
		commands.set_internal(["cd".to_owned()]);
		let mut usage = HashMap::new();
		assert_eq!(commands.best("ca", &usage), Some("cal"));
		usage.insert("cat".to_owned(), 3);
		assert_eq!(commands.best("ca", &usage), Some("cat"));
		assert_eq!(commands.best("c", &usage), Some("cat"));
		usage.clear();
		assert_eq!(commands.best("c", &usage), Some("cd"));
		assert_eq!(commands.best("cat", &usage), Some("catch"));
		assert_eq!(commands.best("x", &usage), None);
	}

	#[test]
	fn scans_path() {
		let path = std::env::var("PATH").unwrap_or_default();
		let (names, _) = scan(&path);
		let shell = if cfg!(windows) { "cmd" } else { "sh" };
		assert!(
			names.iter().any(|n| n.eq_ignore_ascii_case(shell)),
			"{} names",
			names.len()
		);
	}
}
