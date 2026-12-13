//! Just enough shell lexing to find the word under the cursor.

/// The word being typed at the end of `line`.
pub struct LastWord {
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
	scan.quote.is_none() && scan.command_position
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
		unescaped: unescape(raw),
		is_command_position: command_position,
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

	#[test]
	fn escape_roundtrip() {
		assert_eq!(escape("My Doc (1)"), "My\\ Doc\\ \\(1\\)");
		assert_eq!(unescape(&escape("a b&c")), "a b&c");
	}
}
