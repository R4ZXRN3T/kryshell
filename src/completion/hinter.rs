//! Fish-style autosuggestions: history first, then paths.

use super::{SharedSuggestState, SuggestState, paths, words};
use nu_ansi_term::{Color, Style};

pub struct KrshHinter {
	state: SharedSuggestState,
	style: Style,
	/// The current suggestion: text to append after the cursor.
	current: String,
}

impl KrshHinter {
	pub fn new(state: SharedSuggestState) -> Self {
		Self {
			state,
			style: Style::new().fg(Color::DarkGray),
			current: String::new(),
		}
	}
}

impl reedline::Hinter for KrshHinter {
	fn handle(
		&mut self,
		line: &str,
		pos: usize,
		_history: &dyn reedline::History,
		use_ansi_coloring: bool,
		_cwd: &str,
	) -> String {
		self.current.clear();
		// Only suggest at the end of a non-blank line, like fish.
		if pos != line.len() || line.trim().is_empty() {
			return String::new();
		}
		let Ok(state) = self.state.lock() else {
			return String::new();
		};
		self.current = suggest(&state, line).unwrap_or_default();

		if use_ansi_coloring && !self.current.is_empty() {
			self.style.paint(&self.current).to_string()
		} else {
			self.current.clone()
		}
	}

	fn complete_hint(&self) -> String {
		self.current.clone()
	}

	fn next_hint_token(&self) -> String {
		next_token(&self.current).to_owned()
	}

	fn continues_text_before_cursor(&self) -> bool {
		true
	}
}

/// The suggestion for `line`, as text to append.
pub fn suggest(state: &SuggestState, line: &str) -> Option<String> {
	history_suggestion(state, line).or_else(|| path_suggestion(state, line))
}

/// The newest history entry extending `line`, preferring entries that ran in the
/// current directory and succeeded.
fn history_suggestion(state: &SuggestState, line: &str) -> Option<String> {
	let cwd = state.cwd.to_string_lossy();
	// Tiers: 0 = same dir and succeeded, 1 = succeeded, 2 = anything.
	let mut best: [Option<&str>; 3] = [None; 3];
	for entry in state.newest_first() {
		if entry.cmd.len() <= line.len() || !entry.cmd.starts_with(line) {
			continue;
		}
		let tier = match (entry.success, entry.cwd.as_deref() == Some(&*cwd)) {
			(true, true) => 0,
			(true, false) => 1,
			(false, _) => 2,
		};
		if best[tier].is_none() {
			best[tier] = Some(&entry.cmd);
			if tier == 0 {
				break;
			}
		}
	}
	best.into_iter()
		.flatten()
		.next()
		.map(|cmd| cmd[line.len()..].to_owned())
}

fn path_suggestion(state: &SuggestState, line: &str) -> Option<String> {
	let word = words::last_word(line)?;
	paths::suggest(&word, &state.cwd, state.home.as_deref())
}

/// Leading whitespace plus the next word (including a trailing path separator,
/// so Ctrl-→ accepts paths one component at a time).
fn next_token(hint: &str) -> &str {
	let start = hint.len() - hint.trim_start().len();
	let mut end = hint.len();
	for (i, c) in hint[start..].char_indices() {
		let i = start + i;
		if c.is_whitespace() {
			end = i;
			break;
		}
		if c == '/' || c == '\\' {
			end = i + 1;
			break;
		}
	}
	&hint[..end]
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::path::PathBuf;

	fn state(cwd: &str, entries: &[(&str, &str, i32)]) -> SuggestState {
		let mut s = SuggestState {
			cwd: PathBuf::from(cwd),
			..Default::default()
		};
		for (cmd, dir, exit) in entries {
			s.push(*cmd, Some((*dir).to_owned()), Some(*exit));
		}
		s
	}

	#[test]
	fn newest_matching_history_wins() {
		let s = state("/a", &[("git status", "/a", 0), ("git stash", "/a", 0)]);
		assert_eq!(history_suggestion(&s, "git st").as_deref(), Some("ash"));
		assert_eq!(history_suggestion(&s, "git stash"), None);
		assert_eq!(history_suggestion(&s, "cargo"), None);
	}

	#[test]
	fn prefers_same_directory_and_success() {
		let s = state(
			"/a",
			&[
				("make good", "/a", 0),
				("make other-dir", "/b", 0),
				("make failed", "/a", 2),
			],
		);
		assert_eq!(history_suggestion(&s, "make ").as_deref(), Some("good"));
		let s = state("/c", &[("make ok", "/b", 0), ("make failed", "/c", 1)]);
		assert_eq!(history_suggestion(&s, "make ").as_deref(), Some("ok"));
		let s = state("/c", &[("make failed", "/c", 1)]);
		assert_eq!(history_suggestion(&s, "make ").as_deref(), Some("failed"));
	}

	#[test]
	fn tokens() {
		assert_eq!(next_token(" status --short"), " status");
		assert_eq!(next_token("src/files/x.rs"), "src/");
		assert_eq!(next_token("abc"), "abc");
	}
}
