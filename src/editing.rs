//! Line-editing commands reedline can't do on its own, because they need to know
//! shell syntax. A key binding sends [`ReedlineEvent::ExecuteHostCommand`], which
//! makes `read_line` return without losing the line; [`handle`] edits the buffer
//! and the caller resumes reading.

use reedline::{EditCommand, Reedline, ReedlineEvent};

/// Deletes the shell argument (word in the shell's sense) before the cursor.
const BACKSPACE_ARGUMENT: &str = "krsh:backspace-argument";

pub fn backspace_argument() -> ReedlineEvent {
	ReedlineEvent::ExecuteHostCommand(BACKSPACE_ARGUMENT.to_owned())
}

/// Runs a host command sent by one of kryshell's key bindings. Returns false for a
/// command that isn't kryshell's.
pub fn handle(editor: &mut Reedline, command: &str) -> bool {
	match command {
		BACKSPACE_ARGUMENT => {
			let pos = editor.current_insertion_point();
			let start = argument_start(&editor.current_buffer_contents()[..pos]);
			if start < pos {
				editor.run_edit_commands(&[
					EditCommand::MoveToPosition {
						position: start,
						select: true,
					},
					EditCommand::EraseSelection,
				]);
			}
			true
		}
		_ => false,
	}
}

/// Where the last argument of `text` starts, together with any blanks after it:
/// deleting from there to the end removes one argument, like Alt-Backspace in
/// bash removes one word. Quotes and backslashes keep an argument together
/// (`"my file"` is one), and operators like `|`, `&&` or `>` count as arguments
/// of their own.
pub fn argument_start(text: &str) -> usize {
	#[derive(PartialEq)]
	enum Kind {
		Blank,
		Word,
		Operator,
	}
	let mut start = 0;
	let mut prev = Kind::Blank;
	let mut quote: Option<char> = None;
	let mut escaped = false;
	for (i, c) in text.char_indices() {
		let kind = if escaped {
			escaped = false;
			Kind::Word
		} else if let Some(q) = quote {
			if c == q {
				quote = None;
			} else if c == '\\' && q == '"' {
				escaped = true;
			}
			Kind::Word
		} else {
			match c {
				'\\' => {
					escaped = true;
					Kind::Word
				}
				'\'' | '"' | '`' => {
					quote = Some(c);
					Kind::Word
				}
				c if c.is_whitespace() => Kind::Blank,
				'|' | '&' | ';' | '<' | '>' | '(' | ')' => Kind::Operator,
				_ => Kind::Word,
			}
		};
		if kind != Kind::Blank && kind != prev {
			start = i;
		}
		prev = kind;
	}
	start
}

#[cfg(test)]
mod tests {
	use super::argument_start;

	/// What Alt-Backspace leaves of `text` with the cursor at its end.
	fn after(text: &str) -> &str {
		&text[..argument_start(text)]
	}

	#[test]
	fn deletes_one_argument() {
		assert_eq!(after("ls -la /usr/local/bin"), "ls -la ");
		assert_eq!(after("ls -la "), "ls ");
		assert_eq!(after("ls   "), "");
		assert_eq!(after("ls"), "");
		assert_eq!(after(""), "");
	}

	#[test]
	fn quotes_and_escapes_keep_an_argument_together() {
		assert_eq!(after("cp \"my file.txt\""), "cp ");
		assert_eq!(after("cp 'a b' c\\ d"), "cp 'a b' ");
		assert_eq!(after("echo \"unclosed quote"), "echo ");
		assert_eq!(after("echo \"a \\\" b\""), "echo ");
		assert_eq!(after("echo pre\"fix suf\"fix"), "echo ");
	}

	#[test]
	fn operators_are_arguments_of_their_own() {
		assert_eq!(after("ls | grep x"), "ls | grep ");
		assert_eq!(after("ls | "), "ls ");
		assert_eq!(after("a&&b"), "a&&");
		assert_eq!(after("a&&"), "a");
		assert_eq!(after("echo hi >"), "echo hi ");
	}

	#[test]
	fn multibyte_text() {
		assert_eq!(after("echo héllo wörld"), "echo héllo ");
	}
}
