//! Reading and writing the history file.
//!
//! Default format is JSON Lines (one entry per line). If `$HISTFILE` points at an
//! existing bash history, it is read and written in bash's format instead
//! (`#<unix seconds>` line before each command), so it never gets mixed formats.
//!
//! Every write opens, appends and closes the file under a lock, so several
//! sessions can share one history file safely. Needs Rust 1.89+ (`File::lock`).

use crate::files::paths::ensure_parent_dir;
use serde::{Deserialize, Serialize};
use std::{
	ffi::OsString,
	fs::{self, File, OpenOptions},
	io::{self, BufRead, BufReader, BufWriter, Read, Write},
	path::{Path, PathBuf},
	time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
	pub cmd: String,
	/// Start time in unix milliseconds; 0 = unknown (e.g. imported bash history).
	#[serde(default)]
	pub ts: i64,
	/// Duration in milliseconds.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub dur: Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub exit: Option<i32>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub cwd: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub sid: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub host: Option<String>,
}

impl HistoryEntry {
	/// New entry stamped with the current time; fill in the rest after the command ran.
	pub fn new(cmd: impl Into<String>) -> Self {
		Self {
			cmd: cmd.into(),
			ts: now_ms(),
			dur: None,
			exit: None,
			cwd: None,
			sid: None,
			host: None,
		}
	}
}

pub fn now_ms() -> i64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map(|d| d.as_millis() as i64)
		.unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
	Jsonl,
	Bash,
}

/// Look at the first non-whitespace byte. `None` = missing or empty file.
pub fn detect_format(path: &Path) -> io::Result<Option<Format>> {
	let mut file = match File::open(path) {
		Ok(f) => f,
		Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
		Err(e) => return Err(e),
	};
	let mut buf = [0u8; 256];
	let n = file.read(&mut buf)?;
	Ok(match buf[..n].iter().find(|b| !b.is_ascii_whitespace()) {
		None => None,
		Some(b'{') => Some(Format::Jsonl),
		Some(_) => Some(Format::Bash),
	})
}

pub struct History {
	path: PathBuf,
	format: Format,
}

impl History {
	/// Open a history file. `preferred` is used when the file is missing or empty;
	/// an existing file always keeps its own format.
	pub fn open(path: impl Into<PathBuf>, preferred: Format) -> io::Result<Self> {
		let path = path.into();
		let format = detect_format(&path)?.unwrap_or(preferred);
		Ok(Self { path, format })
	}

	#[cfg(test)]
	pub fn format(&self) -> Format {
		self.format
	}

	/// Read all entries, oldest first. A missing file is an empty history;
	/// broken lines (e.g. half-written after a crash) are skipped.
	pub fn load(&self) -> io::Result<Vec<HistoryEntry>> {
		let file = match File::open(&self.path) {
			Ok(f) => f,
			Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
			Err(e) => return Err(e),
		};
		match self.format {
			Format::Jsonl => {
				let mut out = Vec::new();
				for line in BufReader::new(file).split(b'\n') {
					let line = line?;
					if line.iter().all(u8::is_ascii_whitespace) {
						continue;
					}
					if let Ok(entry) = serde_json::from_slice::<HistoryEntry>(&line) {
						out.push(entry);
					}
				}
				Ok(out)
			}
			Format::Bash => {
				let mut bytes = Vec::new();
				BufReader::new(file).read_to_end(&mut bytes)?;
				Ok(parse_bash(&String::from_utf8_lossy(&bytes)))
			}
		}
	}

	/// Append one entry. Call this right after each command finishes.
	pub fn append(&self, entry: &HistoryEntry) -> io::Result<()> {
		let bytes = self.encode(entry)?;
		ensure_parent_dir(&self.path)?;
		let _lock = self.lock()?;
		let mut file = private_opts().append(true).open(&self.path)?;
		file.write_all(&bytes) // one write per entry
	}

	/// Keep only the newest `max` entries (`HISTFILESIZE`). Rewrites via temp file + rename.
	#[cfg_attr(not(test), expect(dead_code, reason = "HISTFILESIZE is not wired up yet"))]
	pub fn truncate(&self, max: usize) -> io::Result<()> {
		ensure_parent_dir(&self.path)?;
		let _lock = self.lock()?;
		let entries = self.load()?;
		if entries.len() <= max {
			return Ok(());
		}
		let tmp = sibling(&self.path, ".tmp");
		{
			let file = private_opts().write(true).truncate(true).open(&tmp)?;
			let mut w = BufWriter::new(file);
			for e in &entries[entries.len() - max..] {
				w.write_all(&self.encode(e)?)?;
			}
			w.into_inner()?.sync_all()?;
		}
		fs::rename(&tmp, &self.path)
	}

	fn encode(&self, e: &HistoryEntry) -> io::Result<Vec<u8>> {
		match self.format {
			Format::Jsonl => {
				let mut v = serde_json::to_vec(e).map_err(io::Error::other)?;
				v.push(b'\n');
				Ok(v)
			}
			Format::Bash => {
				let mut s = String::new();
				if e.ts > 0 {
					s.push_str(&format!("#{}\n", e.ts / 1000));
				}
				s.push_str(&e.cmd);
				s.push('\n');
				Ok(s.into_bytes())
			}
		}
	}

	/// Exclusive lock on `<histfile>.lock`; released when the returned file is dropped.
	fn lock(&self) -> io::Result<File> {
		let file = OpenOptions::new()
			.create(true)
			.truncate(false)
			.write(true)
			.open(sibling(&self.path, ".lock"))?;
		file.lock()?;
		Ok(file)
	}
}

/// `history.jsonl` + `.lock` → `history.jsonl.lock`
fn sibling(path: &Path, suffix: &str) -> PathBuf {
	let mut s = OsString::from(path.as_os_str());
	s.push(suffix);
	PathBuf::from(s)
}

/// Create-if-missing, mode 0600 on Unix.
fn private_opts() -> OpenOptions {
	let mut opts = OpenOptions::new();
	opts.create(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		opts.mode(0o600);
	}
	opts
}

fn parse_ts(line: &str) -> Option<i64> {
	let digits = line.strip_prefix('#')?;
	if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
		return None;
	}
	digits.parse().ok()
}

/// Bash history: plain one-command-per-line, or with `#<secs>` lines
/// (`HISTTIMEFORMAT`), where everything up to the next timestamp is one
/// (possibly multi-line) command.
fn parse_bash(text: &str) -> Vec<HistoryEntry> {
	let entry = |cmd: String, ts: i64| HistoryEntry {
		ts,
		..HistoryEntry::new(cmd)
	};

	if !text.lines().any(|l| parse_ts(l).is_some()) {
		return text
			.lines()
			.filter(|l| !l.trim().is_empty())
			.map(|l| entry(l.to_owned(), 0))
			.collect();
	}

	let mut out = Vec::new();
	let mut ts = 0;
	let mut cur: Option<String> = None;
	for line in text.lines() {
		if let Some(secs) = parse_ts(line) {
			if let Some(cmd) = cur.take() {
				out.push(entry(cmd, ts));
			}
			ts = secs.saturating_mul(1000);
		} else {
			match &mut cur {
				Some(c) => {
					c.push('\n');
					c.push_str(line);
				}
				None => cur = Some(line.to_owned()),
			}
		}
	}
	if let Some(cmd) = cur {
		out.push(entry(cmd, ts));
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;

	fn tmp(name: &str) -> PathBuf {
		let dir = std::env::temp_dir().join(format!("krsh-test-{}-{name}", std::process::id()));
		let _ = fs::remove_dir_all(&dir);
		dir.join("history.jsonl")
	}

	#[test]
	fn jsonl_roundtrip_and_truncate() {
		let path = tmp("jsonl");
		let h = History::open(&path, Format::Jsonl).unwrap();
		for i in 0..5 {
			let mut e = HistoryEntry::new(format!("echo {i}\necho multi"));
			e.exit = Some(i);
			h.append(&e).unwrap();
		}
		// a half-written line must not break loading
		let mut f = OpenOptions::new().append(true).open(&path).unwrap();
		f.write_all(b"{\"cmd\":\"broken").unwrap();
		drop(f);

		let all = h.load().unwrap();
		assert_eq!(all.len(), 5);
		assert_eq!(all[4].cmd, "echo 4\necho multi");

		h.truncate(2).unwrap();
		let kept = h.load().unwrap();
		assert_eq!(kept.iter().map(|e| e.exit).collect::<Vec<_>>(), [Some(3), Some(4)]);
	}

	#[test]
	fn existing_bash_file_stays_bash() {
		let path = tmp("bash");
		fs::create_dir_all(path.parent().unwrap()).unwrap();
		fs::write(
			&path,
			"#1702470000\nls -la\n#1702470005\nfor i in 1 2; do\n  echo $i\ndone\n",
		)
		.unwrap();

		let h = History::open(&path, Format::Jsonl).unwrap();
		assert_eq!(h.format(), Format::Bash);
		h.append(&HistoryEntry {
			ts: 1_702_470_010_000,
			..HistoryEntry::new("pwd")
		})
		.unwrap();

		let all = h.load().unwrap();
		assert_eq!(all.len(), 3);
		assert_eq!(all[1].cmd, "for i in 1 2; do\n  echo $i\ndone");
		assert_eq!(all[2].ts, 1_702_470_010_000);
		assert!(fs::read_to_string(&path).unwrap().ends_with("#1702470010\npwd\n"));
	}
}
