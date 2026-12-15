//! Just enough shell lexing to find the word under the cursor.

/// The word being typed at the end of `line`.
pub struct LastWord {
	/// Where the word starts in the line.
	pub start: usize,
	/// The word with backslash escapes removed.
	pub unescaped: String,
	/// Whether it's the first word of a command (i.e. a command name).
	pub is_command_position: bool,
}

/// Characters that end a word.
fn is_separator(c: char) -> bool {
	c.is_whitespace() || matches!(c, ';' | '|' | '&' | '<' | '>' | '(' | ')')
}

/// Characters after which the next word is a command name.
fn starts_command(c: char) -> bool {
	matches!(c, ';' | '|' | '&' | '(' | '\n')
}

/// Result of scanning a line up to its end.
struct Scan {
	word_start: usize,
	quote: Option<char>,
	escaped: bool,
	command_position: bool,
}

/// Whether the word being typed at the end of `line` (possibly empty) is a command name.
pub fn is_command_position(line: &str) -> bool {
	let scan = scan(line);
	scan.quote.is_none() && (scan.command_position || unwrap(line, line.len()).is_some_and(|u| u.at_command))
}

/// A line with wrapper commands (`sudo`, `time`, …, see [`crate::wrappers`])
/// cut out of the command being completed: `sudo -E apt ins` → `apt ins`.
#[derive(Debug, PartialEq, Eq)]
pub struct Unwrapped {
	pub line: String,
	pub pos: usize,
	/// Where the cut was made, and how many bytes were cut.
	pub at: usize,
	pub removed: usize,
	/// Whether the word at `pos` is now the command name.
	pub at_command: bool,
}

/// Unwraps the command `pos` is in, if it starts with a wrapper and `pos` is in
/// or after the wrapped command. `None` while still in the wrapper's own options.
pub fn unwrap(line: &str, pos: usize) -> Option<Unwrapped> {
	let before = line.get(..pos)?;
	let words = command_words(before);
	let (current, complete) = words.split_last()?;

	// Assignments and keywords in front of the command (`A=1 sudo`, `if sudo`).
	let first = complete
		.iter()
		.position(|&(start, end)| !is_prefix_word(&before[start..end]))?;
	let mut args = crate::wrappers::Args::start(&unquote(&before[complete[first].0..complete[first].1]))?;
	let mut inner = None;
	for &(start, end) in &complete[first + 1..] {
		if args.next(&unquote(&before[start..end])) == crate::wrappers::Arg::Command {
			inner = Some(start);
			match crate::wrappers::Args::start(&unquote(&before[start..end])) {
				Some(next) => args = next,
				// The wrapped command is found; the cursor is in its arguments.
				None => return Some(cut(line, pos, complete[first].0, start, false)),
			}
		}
	}
	// A lone `-` being typed is the start of an option.
	let typed = unquote(&before[current.0..current.1]);
	let at_command = typed != "-" && args.next(&typed) == crate::wrappers::Arg::Command;
	let inner = if at_command { current.0 } else { inner? };
	Some(cut(line, pos, complete[first].0, inner, at_command))
}

fn cut(line: &str, pos: usize, from: usize, to: usize, at_command: bool) -> Unwrapped {
	Unwrapped {
		line: format!("{}{}", &line[..from], &line[to..]),
		pos: pos - (to - from),
		at: from,
		removed: to - from,
		at_command,
	}
}

/// Words that keep the next word in command position.
fn is_prefix_word(word: &str) -> bool {
	matches!(
		word,
		"!" | "if" | "then" | "else" | "elif" | "while" | "until" | "do" | "{"
	) || crate::wrappers::is_assignment(word)
}

/// Byte ranges of the words of the command `line` ends in. The last one is the
/// word being typed (empty if `line` ends in a separator). Redirections and
/// their targets are left out.
fn command_words(line: &str) -> Vec<(usize, usize)> {
	split_commands(line).pop().unwrap_or_default()
}

/// Byte ranges of the words of every simple command in `line` (split at `;`,
/// `|`, `&`, `(` and newlines). The last command always ends in the word at
/// the end of `line`, which may be empty.
fn split_commands(line: &str) -> Vec<Vec<(usize, usize)>> {
	let mut commands = Vec::new();
	let mut words = Vec::new();
	let mut word_start = 0;
	let mut escaped = false;
	let mut quote: Option<char> = None;
	let mut redirect = false;

	for (i, c) in line.char_indices() {
		if escaped {
			escaped = false;
			continue;
		}
		match quote {
			Some(q) if c == q => quote = None,
			Some(_) => {}
			None if c == '\\' => escaped = true,
			None if c == '\'' || c == '"' => quote = Some(c),
			None if is_separator(c) => {
				if i > word_start {
					if std::mem::take(&mut redirect) {
						// The redirection's target.
					} else {
						words.push((word_start, i));
					}
				}
				if starts_command(c) {
					if !words.is_empty() {
						commands.push(std::mem::take(&mut words));
					}
					redirect = false;
				} else if matches!(c, '<' | '>') {
					// `2>`: the fd number belongs to the redirection.
					if words
						.last()
						.is_some_and(|&(s, e)| e == i && line[s..e].bytes().all(|b| b.is_ascii_digit()))
					{
						words.pop();
					}
					redirect = true;
				}
				word_start = i + c.len_utf8();
			}
			None => {}
		}
	}
	words.push((word_start, line.len()));
	commands.push(words);
	commands
}

/// The words of the command the cursor is in, unquoted, starting at the
/// command name (assignments and keywords in front are skipped). The last one
/// is the word being typed. `None` while the command name itself is typed.
pub struct CommandArgs {
	pub words: Vec<String>,
	/// Where the word being typed starts.
	pub word_start: usize,
	/// The quote the word being typed starts with, if any.
	pub quote: Option<char>,
}

pub fn command_args(line: &str, pos: usize) -> Option<CommandArgs> {
	let before = line.get(..pos)?;
	let ranges = command_words(before);
	let first = ranges.iter().position(|&(s, e)| !is_prefix_word(&before[s..e]))?;
	let ranges = &ranges[first..];
	if ranges.len() < 2 {
		return None;
	}
	let &(word_start, _) = ranges.last()?;
	Some(CommandArgs {
		words: ranges.iter().map(|&(s, e)| unquote(&before[s..e])).collect(),
		word_start,
		quote: before[word_start..].chars().next().filter(|c| matches!(c, '\'' | '"')),
	})
}

/// The names of the commands run by `line`, looking through wrappers:
/// `A=1 sudo ./x | grep y` → `["./x", "grep"]`.
pub fn command_names(line: &str) -> Vec<String> {
	let mut names = Vec::new();
	for ranges in split_commands(line) {
		let words: Vec<String> = ranges.iter().map(|&(s, e)| unquote(&line[s..e])).collect();
		let Some(mut i) = words.iter().position(|w| !w.is_empty() && !is_prefix_word(w)) else {
			continue;
		};
		while let Some(mut args) = crate::wrappers::Args::start(&words[i]) {
			match (i + 1..words.len()).find(|&j| args.next(&words[j]) == crate::wrappers::Arg::Command) {
				Some(j) => i = j,
				None => break,
			}
		}
		names.push(words[i].clone());
	}
	names
}

/// Removes quotes and backslashes (good enough to recognize command names).
fn unquote(word: &str) -> String {
	unescape(&word.replace(['\'', '"'], ""))
}

/// Finds the last word, or `None` if the line ends in a separator or the word
/// is inside quotes or contains expansions (too ambiguous to suggest for).
pub fn last_word(line: &str) -> Option<LastWord> {
	let Scan {
		word_start,
		quote,
		escaped,
		command_position,
	} = scan(line);
	let raw = &line[word_start..];
	if raw.is_empty() || quote.is_some() || escaped || raw.contains(['$', '`', '\'', '"', '*', '?', '[', '{']) {
		return None;
	}
	Some(LastWord {
		start: word_start,
		unescaped: unescape(raw),
		is_command_position: command_position || unwrap(line, line.len()).is_some_and(|u| u.at_command),
	})
}

fn scan(line: &str) -> Scan {
	let mut word_start = 0;
	let mut escaped = false;
	let mut quote: Option<char> = None;
	let mut command_position = true;
	let mut seen_word_since_command = false;

	for (i, c) in line.char_indices() {
		if escaped {
			escaped = false;
			continue;
		}
		match quote {
			Some(q) if c == q => quote = None,
			Some(_) => {}
			None if c == '\\' => escaped = true,
			None if c == '\'' || c == '"' => quote = Some(c),
			None if is_separator(c) => {
				if i > word_start {
					seen_word_since_command = true;
				}
				if starts_command(c) {
					seen_word_since_command = false;
				}
				command_position = !seen_word_since_command;
				word_start = i + c.len_utf8();
			}
			None => {}
		}
	}

	Scan {
		word_start,
		quote,
		escaped,
		command_position,
	}
}

fn unescape(s: &str) -> String {
	let mut out = String::with_capacity(s.len());
	let mut chars = s.chars();
	while let Some(c) = chars.next() {
		if c == '\\' {
			if let Some(next) = chars.next() {
				out.push(next);
			}
		} else {
			out.push(c);
		}
	}
	out
}

/// Backslash-escapes characters the shell would otherwise interpret.
pub fn escape(s: &str) -> String {
	let mut out = String::with_capacity(s.len());
	for c in s.chars() {
		if c.is_whitespace() || "\\'\"$`;|&<>()*?[]{}!#~".contains(c) {
			out.push('\\');
		}
		out.push(c);
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;

	fn word(line: &str) -> Option<(String, bool)> {
		last_word(line).map(|w| (w.unescaped, w.is_command_position))
	}

	#[test]
	fn finds_last_word() {
		assert_eq!(word("ls sr"), Some(("sr".into(), false)));
		assert_eq!(word("car"), Some(("car".into(), true)));
		assert_eq!(word("cat a | gr"), Some(("gr".into(), true)));
		assert_eq!(word("cat <fi"), Some(("fi".into(), false)));
		assert_eq!(word("cd My\\ Doc"), Some(("My Doc".into(), false)));
		assert_eq!(word("true && ./ta"), Some(("./ta".into(), true)));
	}

	#[test]
	fn nothing_to_complete() {
		assert!(word("ls ").is_none());
		assert!(word("echo \"abc").is_none());
		assert!(word("echo $HO").is_none());
		assert!(word("").is_none());
	}

	fn unwrapped(line: &str) -> Option<(String, usize, usize, bool)> {
		unwrap(line, line.len()).map(|u| (u.line, u.at, u.removed, u.at_command))
	}

	#[test]
	fn unwraps_wrappers() {
		assert_eq!(unwrapped("sudo ls"), Some(("ls".into(), 0, 5, true)));
		assert_eq!(unwrapped("sudo "), Some(("".into(), 0, 5, true)));
		assert_eq!(
			unwrapped("sudo -u root apt ins"),
			Some(("apt ins".into(), 0, 13, false))
		);
		assert_eq!(
			unwrapped("echo a; sudo time git "),
			Some(("echo a; git ".into(), 8, 10, false))
		);
		assert_eq!(unwrapped("A=1 env B=2 car"), Some(("A=1 car".into(), 4, 8, true)));
		assert_eq!(
			unwrapped("time -p ls >out sr"),
			Some(("ls >out sr".into(), 0, 8, false))
		);
		assert_eq!(unwrapped("sudo -"), None);
		assert_eq!(unwrapped("sudo -u r"), None);
		assert_eq!(unwrapped("ls sudo x"), None);
		assert_eq!(unwrapped("sud"), None);
		assert!(is_command_position("sudo -E car"));
		assert!(!is_command_position("sudo -u ro"));
	}

	#[test]
	fn escape_roundtrip() {
		assert_eq!(escape("My Doc (1)"), "My\\ Doc\\ \\(1\\)");
		assert_eq!(unescape(&escape("a b&c")), "a b&c");
	}
}
