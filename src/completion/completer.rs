//! Tab completion through brush's bash completion engine.
//!
//! The post-processing (directory slashes, quoting, trailing spaces, trimming
//! the directory part off displayed file names) follows brush-interactive's
//! reedline backend (MIT licensed), which isn't public API.

use crate::shell::Shell;
use brush_core::completion::{Completions, ProcessingOptions};
use brush_core::escape::{self, QuoteMode, QuoteOptions};
use brush_core::sys::fs::{ends_with_path_separator, rfind_path_separator};
use nu_ansi_term::{Color, Style};
use reedline::{CompletionResult, Span, Suggestion};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use tokio::runtime::Handle;
use tokio::sync::Mutex;

pub type SharedShell = Arc<Mutex<Shell>>;

pub struct ShellCompleter {
	shell: SharedShell,
	runtime: Handle,
}

impl ShellCompleter {
	pub fn new(shell: SharedShell, runtime: Handle) -> Self {
		Self { shell, runtime }
	}
}

impl reedline::Completer for ShellCompleter {
	fn complete(&mut self, line: &str, pos: usize) -> CompletionResult {
		// After `sudo`, `time`, …, complete the wrapped command as if it stood alone.
		let unwrapped = super::words::unwrap(line, pos);
		let (line, pos) = match &unwrapped {
			Some(u) => (u.line.as_str(), u.pos),
			None => (line, pos),
		};
		// Called from the REPL thread while reedline reads input, i.e. outside the
		// runtime and while nobody else holds the shell.
		let completions = self.runtime.block_on(async {
			let mut shell = self.shell.lock().await;
			let working_dir = shell.working_dir().to_path_buf();
			let completions = tokio::select! {
				result = shell.complete(line, pos) => result.ok(),
				_ = brush_core::sys::signal::await_ctrl_c() => None,
			};
			completions.map(|c| (c, working_dir))
		});

		let mut suggestions = match completions {
			Some((completions, working_dir)) => to_suggestions(line, pos, completions, &working_dir),
			None => Vec::new(),
		};
		if let Some(u) = unwrapped {
			for span in suggestions.iter_mut().map(|s| &mut s.span) {
				if span.start >= u.at {
					span.start += u.removed;
					span.end += u.removed;
				}
			}
		}
		CompletionResult::fresh(suggestions)
	}
}

fn to_suggestions(line: &str, pos: usize, completions: Completions, working_dir: &Path) -> Vec<Suggestion> {
	let quote_char = open_quote(line, pos);
	let at_end = pos == line.len();
	let Completions {
		insertion_index,
		delete_count,
		candidates,
		options,
	} = completions;

	let command_position = line.get(..pos).is_some_and(super::words::is_command_position);
	let mut seen = HashSet::new();
	candidates
		.into_iter()
		.filter_map(|c| {
			if command_position {
				as_command(c, working_dir)
			} else {
				Some(c)
			}
		})
		.filter(|c| seen.insert(c.clone()))
		.map(|c| postprocess(c, &options, working_dir, at_end, quote_char))
		.map(|c| to_suggestion(line, c, insertion_index, delete_count, &options))
		.collect()
}

/// Cleans up a command-name candidate. On Windows brush offers `cargo.exe` and
/// plain files of the current directory; commands are typed as `cargo`, and
/// files without an executable extension can't be run.
fn as_command(candidate: String, working_dir: &Path) -> Option<String> {
	if !cfg!(windows) || candidate.contains(['/', '\\']) {
		return Some(candidate);
	}
	let path = working_dir.join(&candidate);
	if path.is_dir() {
		return Some(candidate);
	}
	if let Some(dot) = candidate.rfind('.') {
		let ext = candidate[dot..].to_ascii_uppercase();
		if executable_extensions().contains(&ext) {
			// A local `x.exe` needs `./x.exe`; only strip names found on PATH.
			if path.is_file() {
				return None;
			}
			return Some(candidate[..dot].to_owned());
		}
	}
	// Builtins, functions and aliases have no extension and aren't local files.
	(!path.is_file()).then_some(candidate)
}

/// `PATHEXT`, uppercased (e.g. `.EXE`, `.CMD`).
fn executable_extensions() -> &'static [String] {
	static EXTS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
	EXTS.get_or_init(|| {
		std::env::var("PATHEXT")
			.unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned())
			.split(';')
			.filter(|e| !e.is_empty())
			.map(str::to_ascii_uppercase)
			.collect()
	})
}

/// The quote character open at `pos`, if any.
fn open_quote(line: &str, pos: usize) -> Option<char> {
	let mut quote = None;
	let mut escaped = false;
	for (i, c) in line.char_indices() {
		if i >= pos {
			break;
		}
		if escaped {
			escaped = false;
		} else if let Some(q) = quote {
			if c == q {
				quote = None;
			}
		} else if c == '\\' {
			escaped = true;
		} else if c == '\'' || c == '"' {
			quote = Some(c);
		}
	}
	quote
}

fn postprocess(
	mut candidate: String,
	options: &ProcessingOptions,
	working_dir: &Path,
	at_end: bool,
	quote_char: Option<char>,
) -> String {
	if options.treat_as_filenames {
		if !ends_with_path_separator(&candidate) && working_dir.join(&candidate).is_dir() {
			candidate.push('/');
		}
		if !options.no_autoquote_filenames {
			let mode = match quote_char {
				Some('\'') => QuoteMode::SingleQuote,
				Some('"') => QuoteMode::DoubleQuote,
				_ => QuoteMode::BackslashEscape,
			};
			let quote_options = QuoteOptions::builder().preferred_mode(mode).leave_tilde(true).build();
			candidate = escape::quote(&candidate, &quote_options).into_owned();
		}
	}
	let is_dir = options.treat_as_filenames && ends_with_path_separator(&candidate);
	if at_end && !options.no_trailing_space_at_end_of_line && !is_dir {
		candidate.push(' ');
	}
	candidate
}

fn to_suggestion(
	line: &str,
	mut candidate: String,
	mut start: usize,
	mut delete_count: usize,
	options: &ProcessingOptions,
) -> Suggestion {
	let mut style = Style::new();
	if options.treat_as_filenames {
		if ends_with_path_separator(&candidate) {
			style = style.fg(Color::Blue).bold();
		}
		// Show and replace only the last path component.
		if let Some(removed) = line.get(start..start + delete_count)
			&& let Some(sep) = rfind_path_separator(removed)
			&& candidate.starts_with(removed)
		{
			candidate = candidate.split_off(sep + 1);
			start += sep + 1;
			delete_count -= sep + 1;
		}
	}

	let append_whitespace = candidate.ends_with(' ');
	if append_whitespace {
		candidate.pop();
	}

	Suggestion {
		value: candidate,
		style: Some(style),
		span: Span {
			start,
			end: start + delete_count,
		},
		append_whitespace,
		..Default::default()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use reedline::Completer;

	/// Runs from the crate root, where `src/` and `Cargo.toml` exist.
	#[test]
	fn completes_paths_and_commands() {
		let rt = tokio::runtime::Builder::new_multi_thread()
			.enable_all()
			.build()
			.unwrap();
		let shell = rt
			.block_on(
				brush_core::Shell::builder_with_extensions::<crate::shell::Extensions>()
					.working_dir(std::env::current_dir().unwrap())
					.build(),
			)
			.unwrap();
		let mut completer = ShellCompleter::new(Arc::new(Mutex::new(shell)), rt.handle().clone());

		let values = |c: &mut ShellCompleter, line: &str| -> Vec<(String, Span, bool)> {
			let CompletionResult::Fresh { suggestions, .. } = c.complete(line, line.len()) else {
				panic!("expected fresh results");
			};
			suggestions
				.iter()
				.map(|s| (s.value.clone(), s.span, s.append_whitespace))
				.collect()
		};

		let dirs = values(&mut completer, "ls sr");
		assert_eq!(dirs, vec![("src/".to_owned(), Span { start: 3, end: 5 }, false)]);

		let nested = values(&mut completer, "cat src/ma");
		assert_eq!(nested, vec![("main.rs".to_owned(), Span { start: 8, end: 10 }, true)]);

		let files = values(&mut completer, "cat Cargo.");
		let names: Vec<_> = files.iter().map(|f| f.0.as_str()).collect();
		assert!(
			names.contains(&"Cargo.toml") && names.contains(&"Cargo.lock"),
			"{names:?}"
		);

		let wrapped = values(&mut completer, "sudo -E cat src/ma");
		assert_eq!(wrapped, vec![("main.rs".to_owned(), Span { start: 16, end: 18 }, true)]);

		let wrapped_command = values(&mut completer, "time carg");
		assert!(
			wrapped_command
				.iter()
				.any(|c| c.0 == "cargo" && c.1 == Span { start: 5, end: 9 }),
			"{wrapped_command:?}"
		);

		let commands = values(&mut completer, "carg");
		let names: Vec<_> = commands.iter().map(|c| c.0.as_str()).collect();
		assert!(names.contains(&"cargo"), "{names:?}");
		if cfg!(windows) {
			assert!(
				!names.iter().any(|n| n.ends_with(".exe") || n.starts_with("Cargo.")),
				"{names:?}"
			);
		}
	}
}
