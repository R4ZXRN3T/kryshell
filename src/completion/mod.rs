//! Fish-style completion.
//!
//! * **Autosuggestions** (gray text after the cursor, accepted with →, End or
//!   Ctrl-E, one word at a time with Ctrl-→): [`hinter::KrshHinter`]. It tries
//!   history first, then command names (from [`commands`]), then paths.
//! * **Tab completion** (menu): [`completer::ShellCompleter`]. Arguments of
//!   commands [carapace](carapace) knows come from carapace, with
//!   descriptions; everything else from brush's bash completion engine
//!   (commands, paths, variables, `complete` specs). If nothing matches, a
//!   fish-style [fuzzy] fallback looks further. Tab puts the first completion
//!   straight into the line and cycles through the rest; Esc undoes it
//!   ([`menu::PreviewMenu`]).

pub mod carapace;
pub mod commands;
pub mod completer;
mod fuzzy;
pub mod hinter;
pub mod menu;
mod paths;
mod words;

use commands::SharedCommands;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// How many history entries are kept for suggestions.
const MAX_ENTRIES: usize = 50_000;

/// One past command, as far as suggestions care.
pub struct SuggestEntry {
	pub cmd: String,
	pub cwd: Option<String>,
	pub success: bool,
	/// Runs a command by a relative path (`./build.sh`), so it's only
	/// suggested in the directory it ran in.
	pub dir_bound: bool,
}

/// What the hinter needs from the shell; refreshed by the REPL before each prompt.
#[derive(Default)]
pub struct SuggestState {
	/// The shell's working directory (brush tracks it separately from the process's).
	pub cwd: PathBuf,
	pub home: Option<PathBuf>,
	/// How the suggestion is shown.
	pub style: nu_ansi_term::Style,
	/// Command names, for suggesting a command nobody typed before.
	pub commands: SharedCommands,
	/// Answers file system questions without blocking typing.
	pub fs: crate::fscache::FsCache,
	/// Oldest first.
	entries: Vec<SuggestEntry>,
	/// How often each command name was run, according to `entries`.
	usage: HashMap<String, u32>,
}

pub type SharedSuggestState = Arc<Mutex<SuggestState>>;

impl SuggestState {
	pub fn new(home: Option<PathBuf>, commands: SharedCommands, fs: crate::fscache::FsCache) -> Self {
		Self {
			home,
			commands,
			fs,
			..Default::default()
		}
	}

	pub fn push(&mut self, cmd: impl Into<String>, cwd: Option<String>, exit: Option<i32>) {
		let cmd = cmd.into();
		let names = words::command_names(&cmd);
		let dir_bound = names.iter().any(|n| is_dir_relative(n));
		for name in names {
			*self.usage.entry(name).or_default() += 1;
		}
		self.entries.push(SuggestEntry {
			cmd,
			cwd,
			// Unknown status (e.g. imported bash history) counts as success.
			success: exit.is_none_or(|e| e == 0),
			dir_bound,
		});
		if self.entries.len() > MAX_ENTRIES {
			let excess = self.entries.len() - MAX_ENTRIES;
			for entry in self.entries.drain(..excess) {
				for name in words::command_names(&entry.cmd) {
					if let Some(count) = self.usage.get_mut(&name) {
						*count -= 1;
						if *count == 0 {
							self.usage.remove(&name);
						}
					}
				}
			}
		}
	}

	/// Newest first.
	fn newest_first(&self) -> impl Iterator<Item = &SuggestEntry> {
		self.entries.iter().rev()
	}
}

/// Whether a command name is a path relative to the working directory
/// (`./x`, `../x`, `bin/x`), as opposed to a name looked up on `PATH` or an
/// absolute path (`/usr/bin/x`, `~/x`, `C:\x`).
fn is_dir_relative(name: &str) -> bool {
	let is_sep = |c: char| c == '/' || (cfg!(windows) && c == '\\');
	if !(name.starts_with('.') || name.contains(is_sep)) || name.starts_with('~') {
		return false;
	}
	!Path::new(name).has_root() && !is_drive_path(name)
}

/// A Windows drive path: `C:\x`, `C:/x`.
fn is_drive_path(name: &str) -> bool {
	let b = name.as_bytes();
	b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn dir_relative_commands() {
		assert!(is_dir_relative("./build.sh"));
		assert!(is_dir_relative("../x"));
		assert!(is_dir_relative("target/debug/krsh"));
		assert!(is_dir_relative(".venv/bin/python"));
		assert!(!is_dir_relative("cargo"));
		assert!(!is_dir_relative("/usr/bin/env"));
		assert!(!is_dir_relative("~/bin/x"));
		assert!(!is_dir_relative("C:/tools/x.exe"));
		assert!(!is_dir_relative("C:\\tools\\x.exe"));
	}
}
