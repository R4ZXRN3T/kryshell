//! Fish-style autosuggestions: history first, then command names, then paths.

use super::{SharedSuggestState, SuggestState, paths, words};

pub struct KrshHinter {
	state: SharedSuggestState,
	/// The current suggestion: text to append after the cursor.
	current: String,
}

impl KrshHinter {
	pub fn new(state: SharedSuggestState) -> Self {
		Self {
			state,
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
		let style = state.style;

		if use_ansi_coloring && !self.current.is_empty() {
			style.paint(&self.current).to_string()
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
	history_suggestion(state, line)
		.or_else(|| command_suggestion(state, line))
		.or_else(|| path_suggestion(state, line))
}

/// The newest history entry extending `line`, preferring entries that ran in the
/// current directory and succeeded. Like fish, entries that can't work here
/// are skipped: relative commands (`./x`) from other directories, and `cd`
/// into directories that don't exist from here.
fn history_suggestion(state: &SuggestState, line: &str) -> Option<String> {
	let cwd = state.cwd.to_string_lossy();
	// Tiers: 0 = same dir and succeeded, 1 = succeeded, 2 = anything.
	let mut best: [Option<&str>; 3] = [None; 3];
	for entry in state.newest_first() {
		if entry.cmd.len() <= line.len() || !entry.cmd.starts_with(line) {
			continue;
		}
		let same_dir = entry.cwd.as_deref() == Some(&*cwd);
		if !same_dir && (entry.dir_bound || !cd_target_exists(state, &entry.cmd)) {
			continue;
		}
		let tier = match (entry.success, same_dir) {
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

/// For `cd <dir>`, whether `<dir>` exists from the current directory (as far
/// as known yet; see [`crate::fscache`]). Other commands pass.
fn cd_target_exists(state: &SuggestState, cmd: &str) -> bool {
	let mut parts = cmd.split_whitespace();
	if parts.next() != Some("cd") {
		return true;
	}
	let (Some(target), None) = (parts.next(), parts.next()) else {
		return true;
	};
	if target.contains(['$', '`', '\'', '"', '\\', '*']) || target == "-" {
		return true;
	}
	let path = match target.strip_prefix('~') {
		Some(rest) if rest.is_empty() || rest.starts_with('/') => match &state.home {
			Some(home) => home.join(rest.trim_start_matches('/')),
			None => return true,
		},
		_ => state.cwd.join(target),
	};
	state.fs.meta(&path).is_some_and(|m| m.is_dir)
}

/// A command name extending the word being typed, if it's in command position.
fn command_suggestion(state: &SuggestState, line: &str) -> Option<String> {
	let word = words::last_word(line)?;
	let typed = word.unescaped.as_str();
	if !word.is_command_position || typed.contains(['/', '\\']) || typed.starts_with(['.', '~']) {
		return None;
	}
	let commands = state.commands.read().ok()?;
	let name = commands.best(typed, &state.usage)?;
	Some(words::escape(&name[typed.len()..]))
}

fn path_suggestion(state: &SuggestState, line: &str) -> Option<String> {
	let word = words::last_word(line)?;
	paths::suggest(&word, &state.cwd, state.home.as_deref(), &state.fs)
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

	#[test]
	fn skips_history_that_cannot_work_here() {
		let s = state("/a", &[("./build.sh --release", "/b", 0), ("cd nowhere-xyz", "/b", 0)]);
		assert_eq!(history_suggestion(&s, "./bu"), None);
		assert_eq!(history_suggestion(&s, "cd no"), None);
		let s = state("/b", &[("./build.sh --release", "/b", 0)]);
		assert_eq!(history_suggestion(&s, "./bu").as_deref(), Some("ild.sh --release"));
		let s = state("/a", &[("/usr/bin/env x", "/b", 0), ("ls ./src", "/b", 0)]);
		assert_eq!(history_suggestion(&s, "/usr").as_deref(), Some("/bin/env x"));
		assert_eq!(history_suggestion(&s, "ls").as_deref(), Some(" ./src"));
	}

	#[test]
	fn suggests_commands() {
		let mut s = state("/a", &[("cat x", "/b", 0)]);
		if let Ok(mut c) = s.commands.write() {
			c.set_internal(["cal", "cargo", "cat", "cd"].map(String::from));
		}
		assert_eq!(command_suggestion(&s, "ca").as_deref(), Some("t"));
		assert_eq!(command_suggestion(&s, "ls; car").as_deref(), Some("go"));
		assert_eq!(command_suggestion(&s, "sudo car").as_deref(), Some("go"));
		assert_eq!(command_suggestion(&s, "echo ca"), None);
		assert_eq!(command_suggestion(&s, "cat"), None);
		s.cwd = PathBuf::from("/c");
		assert_eq!(suggest(&s, "ca").as_deref(), Some("t x"));
	}

	fn state(cwd: &str, entries: &[(&str, &str, i32)]) -> SuggestState {
		let mut s = SuggestState {
			cwd: PathBuf::from(cwd),
			fs: crate::fscache::FsCache::blocking(),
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
