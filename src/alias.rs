//! Alias expansion on the source text, before brush parses it.
//!
//! brush (0.6) expands an alias by splicing its body into the command as plain
//! *words*, so an alias containing operators (`alias ff='clear && fastfetch'`)
//! passes `&&` as an argument. Bash instead substitutes the alias text while
//! reading input, so the body is parsed like anything typed. kryshell does the
//! same for interactive input: words in command position are replaced by their
//! alias text here, and brush's own expansion is switched off while the line runs.
//!
//! Like bash:
//! - only unquoted words in command position are expanded (after `;`, `&&`, `|`,
//!   `(`, a newline, `then`, `do`, …, and after leading assignments/redirections);
//! - expansion is recursive, but an alias is never expanded inside itself
//!   (`alias ls='ls --color'` works);
//! - if an alias ends in a blank, the word after it is checked too (`alias sudo='sudo '`).
//!
//! Aliases inside `$(…)` are expanded too; backticks and `eval`ed text are not.
//! Sourced files are expanded command by command, see [`crate::source`].

use brush_core::{Shell, ShellExtensions};
use brush_parser::word::{WordPiece, WordPieceWithSource};
use brush_parser::{ParserOptions, Token, TokenizerOptions, tokenize_str_with_options};
use std::collections::HashMap;

/// While kryshell has switched brush's own alias expansion off (see [`suspend`]):
/// the user's `expand_aliases` setting.
#[derive(Clone, Default)]
struct Suspended(Option<bool>);

/// Whether aliases should be expanded (`shopt expand_aliases`).
pub fn enabled<SE: ShellExtensions>(shell: &Shell<SE>) -> bool {
	match shell.builtin_state::<Suspended>() {
		Some(Suspended(Some(wanted))) => *wanted,
		_ => shell.options().expand_aliases,
	}
}

/// Whether brush's alias expansion is currently switched off by [`suspend`].
pub fn is_suspended<SE: ShellExtensions>(shell: &Shell<SE>) -> bool {
	matches!(shell.builtin_state::<Suspended>(), Some(Suspended(Some(_))))
}

/// Records a change of `expand_aliases` made while suspended; it takes effect on [`resume`].
pub fn set_wanted<SE: ShellExtensions>(shell: &mut Shell<SE>, wanted: bool) {
	shell.options_mut().expand_aliases = false;
	shell.set_builtin_state(Suspended(Some(wanted)));
}

/// Switches brush's alias expansion off, for running text this module already
/// expanded (brush would expand it again). Returns whether it did; pass that to [`resume`].
pub fn suspend<SE: ShellExtensions>(shell: &mut Shell<SE>) -> bool {
	if is_suspended(shell) || !shell.options().expand_aliases {
		return false;
	}
	set_wanted(shell, true);
	true
}

/// Undoes [`suspend`], applying any `shopt expand_aliases` change made meanwhile.
pub fn resume<SE: ShellExtensions>(shell: &mut Shell<SE>, suspended: bool) {
	if suspended {
		let wanted = enabled(shell);
		shell.options_mut().expand_aliases = wanted;
		shell.set_builtin_state(Suspended(None));
	}
}

/// Guards against pathological alias chains.
const MAX_DEPTH: usize = 64;

/// Returns `input` with every alias in command position replaced by its value.
/// Input that cannot be tokenized is returned unchanged (brush reports the error).
pub fn expand(input: &str, aliases: &HashMap<String, String>, options: &ParserOptions) -> String {
	if aliases.is_empty() {
		return input.to_owned();
	}
	let mut active = Vec::new();
	expand_text(input, aliases, options, &mut active).0
}

/// Expands `text`; also returns whether it ends in an alias whose value ends in
/// a blank (so the caller checks the following word as well).
fn expand_text(
	text: &str,
	aliases: &HashMap<String, String>,
	options: &ParserOptions,
	active: &mut Vec<String>,
) -> (String, bool) {
	let Ok(tokens) = tokenize_str_with_options(text, &options.tokenizer_options()) else {
		return (text.to_owned(), false);
	};

	let mut out = String::with_capacity(text.len());
	let mut copied = 0;
	let mut command_position = true;
	// Set right after an alias whose value ends in a blank.
	let mut check_next = false;
	// Words to pass over untouched (redirection targets, heredoc parts).
	let mut skip = 0;

	for token in &tokens {
		match token {
			Token::Operator(op, _) => {
				check_next = false;
				match op.as_str() {
					"<<" | "<<-" => skip = 3, // delimiter, body, closing delimiter
					op if is_redirection(op) => skip = 1,
					_ => command_position = true,
				}
			}
			Token::Word(word, span) => {
				if skip > 0 {
					skip -= 1;
					continue;
				}
				let (start, end) = (span.start.byte_offset, span.end.byte_offset);
				let candidate = (command_position || check_next)
					&& text.get(start..end) == Some(word.as_str())
					&& is_alias_name(word)
					&& !active.contains(word)
					&& active.len() < MAX_DEPTH;
				check_next = false;

				if let Some(value) = aliases.get(word).filter(|_| candidate) {
					active.push(word.clone());
					let (expanded, trailing) = expand_text(value, aliases, options, active);
					active.pop();

					out.push_str(&text[copied..start]);
					out.push_str(&expanded);
					copied = end;
					check_next = value.ends_with([' ', '\t']) || trailing;
					// What follows the alias is in command position only if the alias
					// itself ended with something like `&&` or `;`.
					command_position = ends_in_command_position(value, &options.tokenizer_options());
					continue;
				}

				if let Some(expanded) = expand_substitutions(word, aliases, options, active)
					&& text.get(start..end) == Some(word.as_str())
				{
					out.push_str(&text[copied..start]);
					out.push_str(&expanded);
					copied = end;
				}
				command_position = command_position && keeps_command_position(word);
			}
		}
	}

	out.push_str(&text[copied..]);
	(out, check_next)
}

/// Expands aliases inside the `$(…)` command substitutions of `word`, if it has any.
fn expand_substitutions(
	word: &str,
	aliases: &HashMap<String, String>,
	options: &ParserOptions,
	active: &mut Vec<String>,
) -> Option<String> {
	if !word.contains("$(") {
		return None;
	}
	let pieces = brush_parser::word::parse(word, options).ok()?;
	let mut ranges = Vec::new();
	collect_substitutions(&pieces, &mut ranges);
	if ranges.is_empty() {
		return None;
	}

	let mut out = String::with_capacity(word.len());
	let mut copied = 0;
	for (start, end) in ranges {
		// `$(` … `)`; skip anything the offsets don't line up with.
		let Some(inner) = word.get(start + 2..end.saturating_sub(1)) else {
			continue;
		};
		if start < copied || !word[start..].starts_with("$(") || !word[..end].ends_with(')') {
			continue;
		}
		out.push_str(&word[copied..start + 2]);
		out.push_str(&expand_text(inner, aliases, options, active).0);
		copied = end - 1;
	}
	out.push_str(&word[copied..]);
	Some(out)
}

/// Source ranges of the (outermost) command substitutions among `pieces`.
fn collect_substitutions(pieces: &[WordPieceWithSource], out: &mut Vec<(usize, usize)>) {
	for piece in pieces {
		match &piece.piece {
			WordPiece::CommandSubstitution(_) => out.push((piece.start_index, piece.end_index)),
			WordPiece::DoubleQuotedSequence(inner) | WordPiece::GettextDoubleQuotedSequence(inner) => {
				collect_substitutions(inner, out);
			}
			_ => {}
		}
	}
}

/// Whether, after the given word in command position, the next word is still
/// in command position.
fn keeps_command_position(word: &str) -> bool {
	matches!(
		word,
		"if" | "then" | "else" | "elif" | "do" | "while" | "until" | "!" | "{" | "time"
	) || is_assignment(word)
}

/// Whether a word following `value` would be in command position (e.g. `a &&`).
fn ends_in_command_position(value: &str, options: &TokenizerOptions) -> bool {
	match tokenize_str_with_options(value, options)
		.ok()
		.and_then(|t| t.last().cloned())
	{
		None => true, // empty alias
		Some(Token::Operator(op, _)) => !is_redirection(&op),
		Some(Token::Word(word, _)) => keeps_command_position(&word),
	}
}

fn is_redirection(op: &str) -> bool {
	matches!(
		op,
		"<" | ">" | ">>" | ">|" | "<>" | "<&" | ">&" | "&>" | "&>>" | "<<<" | "<<" | "<<-"
	)
}

/// `NAME=value`, `NAME+=value` or `NAME[i]=value`.
fn is_assignment(word: &str) -> bool {
	let Some(eq) = word.find('=') else {
		return false;
	};
	let name = word[..eq].trim_end_matches('+');
	let name = name.split_once('[').map_or(name, |(n, _)| n);
	let mut chars = name.chars();
	chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
		&& chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Unquoted text that bash would accept as an alias name.
fn is_alias_name(word: &str) -> bool {
	!word.is_empty()
		&& !word
			.chars()
			.any(|c| matches!(c, '\'' | '"' | '\\' | '$' | '`' | '/' | '=') || c.is_whitespace())
}

#[cfg(test)]
mod tests {
	use super::*;

	fn expand_with(input: &str, aliases: &[(&str, &str)]) -> String {
		let aliases = aliases
			.iter()
			.map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
			.collect();
		expand(input, &aliases, &ParserOptions::default())
	}

	#[test]
	fn operators_in_the_body_are_kept() {
		let a = [("ff", "clear && fastfetch")];
		assert_eq!(expand_with("ff", &a), "clear && fastfetch");
		assert_eq!(expand_with("ff --logo none", &a), "clear && fastfetch --logo none");
	}

	#[test]
	fn only_command_positions_are_expanded() {
		let a = [("ll", "ls -la")];
		assert_eq!(expand_with("echo ll", &a), "echo ll");
		assert_eq!(
			expand_with("ll; ll && ll | ll", &a),
			"ls -la; ls -la && ls -la | ls -la"
		);
		assert_eq!(expand_with("X=1 ll", &a), "X=1 ls -la");
		assert_eq!(expand_with("if ll; then ll; fi", &a), "if ls -la; then ls -la; fi");
		assert_eq!(expand_with("(ll)", &a), "(ls -la)");
		assert_eq!(expand_with(">out ll", &a), ">out ls -la");
		assert_eq!(expand_with("echo > ll", &a), "echo > ll");
	}

	#[test]
	fn quoted_words_are_not_expanded() {
		let a = [("ll", "ls -la")];
		assert_eq!(expand_with("\\ll", &a), "\\ll");
		assert_eq!(expand_with("'ll'", &a), "'ll'");
		assert_eq!(expand_with("\"ll\" x", &a), "\"ll\" x");
	}

	#[test]
	fn recursion_stops_at_the_alias_itself() {
		let a = [("ls", "ls --color"), ("ll", "ls -la")];
		assert_eq!(expand_with("ll", &a), "ls --color -la");
		assert_eq!(expand_with("ls", &a), "ls --color");
		let loop_ = [("a", "b"), ("b", "a")];
		assert_eq!(expand_with("a", &loop_), "a");
	}

	#[test]
	fn trailing_blank_expands_the_next_word() {
		let a = [("sudo", "sudo "), ("ll", "ls -la")];
		assert_eq!(expand_with("sudo ll", &a), "sudo  ls -la");
		assert_eq!(expand_with("command ll", &a), "command ll");
	}

	#[test]
	fn command_substitutions_are_expanded() {
		let a = [("ll", "ls -la"), ("ff", "a && b")];
		assert_eq!(expand_with("echo $(ll)", &a), "echo $(ls -la)");
		assert_eq!(
			expand_with("echo \"x $(ff | ll) y\"", &a),
			"echo \"x $(a && b | ls -la) y\""
		);
		assert_eq!(expand_with("echo $(echo $(ll))", &a), "echo $(echo $(ls -la))");
		assert_eq!(expand_with("echo '$(ll)'", &a), "echo '$(ll)'");
		assert_eq!(expand_with("ll $(ll)x", &a), "ls -la $(ls -la)x");
	}

	#[test]
	fn heredocs_are_left_alone() {
		let a = [("ll", "ls -la")];
		assert_eq!(
			expand_with("cat <<EOF\nll\nEOF\nll\n", &a),
			"cat <<EOF\nll\nEOF\nls -la\n"
		);
		assert_eq!(
			expand_with("cat <<EOF | ll\nll\nEOF\n", &a),
			"cat <<EOF | ls -la\nll\nEOF\n"
		);
	}

	#[test]
	fn whitespace_and_comments_are_preserved() {
		let a = [("ll", "ls -la")];
		assert_eq!(expand_with("  ll   x # ll\n", &a), "  ls -la   x # ll\n");
	}
}
