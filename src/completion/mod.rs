//! Fish-style completion.
//!
//! * **Autosuggestions** (gray text after the cursor, accepted with →, End or
//!   Ctrl-E, one word at a time with Ctrl-→): [`hinter::KrshHinter`]. It tries
//!   history first, then completes the last word as a path.
//! * **Tab completion** (menu): [`completer::ShellCompleter`], backed by brush's
//!   bash completion engine (commands, paths, variables, `complete` specs).

pub mod completer;
pub mod hinter;
mod paths;
mod words;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// How many history entries are kept for suggestions.
const MAX_ENTRIES: usize = 50_000;

/// One past command, as far as suggestions care.
pub struct SuggestEntry {
	pub cmd: String,
	pub cwd: Option<String>,
	pub success: bool,
}

/// What the hinter needs from the shell; refreshed by the REPL before each prompt.
#[derive(Default)]
pub struct SuggestState {
	/// The shell's working directory (brush tracks it separately from the process's).
	pub cwd: PathBuf,
	pub home: Option<PathBuf>,
	/// How the suggestion is shown.
	pub style: nu_ansi_term::Style,
	/// Oldest first.
	entries: Vec<SuggestEntry>,
}

pub type SharedSuggestState = Arc<Mutex<SuggestState>>;

impl SuggestState {
	pub fn new(home: Option<PathBuf>) -> Self {
		Self {
			home,
			..Default::default()
		}
	}

	pub fn push(&mut self, cmd: impl Into<String>, cwd: Option<String>, exit: Option<i32>) {
		self.entries.push(SuggestEntry {
			cmd: cmd.into(),
			cwd,
			// Unknown status (e.g. imported bash history) counts as success.
			success: exit.is_none_or(|e| e == 0),
		});
		if self.entries.len() > MAX_ENTRIES {
			let excess = self.entries.len() - MAX_ENTRIES;
			self.entries.drain(..excess);
		}
	}

	/// Newest first.
	fn newest_first(&self) -> impl Iterator<Item = &SuggestEntry> {
		self.entries.iter().rev()
	}
}
