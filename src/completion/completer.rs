//! Tab completion through brush's bash completion engine.
//!
//! The post-processing (directory slashes, quoting, trailing spaces, trimming
//! the directory part off displayed file names) follows brush-interactive's
//! reedline backend (MIT licensed), which isn't public API.

use super::commands::SharedCommands;
use crate::shell::Shell;
use brush_core::completion::{Completions, ProcessingOptions};
use brush_core::escape::{self, QuoteMode, QuoteOptions};
use brush_core::sys::fs::{ends_with_path_separator, rfind_path_separator};
use nu_ansi_term::{Color, Style};
use reedline::{CompletionResult, Span, Suggestion};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::runtime::Handle;
use tokio::sync::Mutex;

pub type SharedShell = Arc<Mutex<Shell>>;

pub struct ShellCompleter {
	shell: SharedShell,
	commands: SharedCommands,
	runtime: Handle,
}

impl ShellCompleter {
	pub fn new(shell: SharedShell, commands: SharedCommands, runtime: Handle) -> Self {
		Self {
			shell,
			commands,
			runtime,
		}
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
		let mut suggestions = self.runtime.block_on(async {
			let mut shell = self.shell.lock().await;
			let working_dir = shell.working_dir().to_path_buf();
			if let Some(suggestions) = self.carapace(&shell, line, pos) {
				return suggestions;
			}
			let completions = tokio::select! {
				result = shell.complete(line, pos) => result.ok(),
				_ = brush_core::sys::signal::await_ctrl_c() => None,
			};
			let mut suggestions = match completions {
				Some(completions) => to_suggestions(line, pos, completions, &working_dir),
				None => Vec::new(),
			};
			if suggestions.is_empty() {
				let home = shell.env_str("HOME").map(|h| PathBuf::from(&*h));
				suggestions = self.fuzzy(line, pos, &working_dir, home.as_deref());
			}
			suggestions
		});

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

impl ShellCompleter {
	/// Completes the arguments of commands carapace knows. `None` to fall back
	/// to brush (no carapace, unknown command, or no results).
	fn carapace(&self, shell: &Shell, line: &str, pos: usize) -> Option<Vec<Suggestion>> {
		let carapace = self.commands.read().ok()?.carapace()?;
		let args = super::words::command_args(line, pos)?;
		let mut words = args.words;
		// Aliases complete like what they stand for (`alias g=git`).
		if let Some(alias) = shell.aliases().get(&words[0]) {
			let expanded: Vec<String> = alias.split_whitespace().map(str::to_owned).collect();
			if !expanded.is_empty() {
				words.splice(..1, expanded);
			}
		}
		words[0] = command_key(&words[0]);
		if !carapace.supports(&words[0]) {
			return None;
		}
		let env = crate::repl::exported_env(shell);
		let export = carapace.complete(&words, shell.working_dir(), &env)?;

		let at_end = pos == line.len();
		let mode = match args.quote {
			Some('\'') => QuoteMode::SingleQuote,
			Some('"') => QuoteMode::DoubleQuote,
			_ => QuoteMode::BackslashEscape,
		};
		let quote_options = QuoteOptions::builder().preferred_mode(mode).leave_tilde(true).build();
		let mut seen = HashSet::new();
		let suggestions: Vec<Suggestion> = export
			.values
			.iter()
			.filter(|v| !v.value.is_empty() && seen.insert(v.value.as_str()))
			.map(|v| Suggestion {
				value: escape::quote(&v.value, &quote_options).into_owned(),
				display_override: (!v.display.is_empty() && v.display != v.value).then(|| v.display.clone()),
				description: (!v.description.is_empty()).then(|| v.description.clone()),
				style: Some(super::carapace::style(&v.style)),
				span: Span {
					start: args.word_start,
					end: pos,
				},
				append_whitespace: at_end && export.wants_space(&v.value),
				..Default::default()
			})
			.collect();
		(!suggestions.is_empty()).then_some(suggestions)
	}

	/// Fish-style fallback when nothing starts with the typed word; see [`super::fuzzy`].
	fn fuzzy(&self, line: &str, pos: usize, working_dir: &Path, home: Option<&Path>) -> Vec<Suggestion> {
		let Some(word) = line.get(..pos).and_then(super::words::last_word) else {
			return Vec::new();
		};
		let span = Span {
			start: word.start,
			end: pos,
		};
		let at_end = pos == line.len();
		let typed = word.unescaped.as_str();

		if word.is_command_position && !typed.contains(['/', '\\']) && !typed.starts_with(['.', '~']) {
			let Ok(commands) = self.commands.read() else {
				return Vec::new();
			};
			return super::fuzzy::commands(commands.all(), typed)
				.into_iter()
				.map(|name| Suggestion {
					value: super::words::escape(&name),
					span,
					append_whitespace: at_end,
					..Default::default()
				})
				.collect();
		}

		let dirs_only = !word.is_command_position
			&& super::words::command_args(line, pos)
				.is_some_and(|a| matches!(a.words[0].as_str(), "cd" | "pushd" | "rmdir"));
		super::fuzzy::paths(typed, working_dir, home, dirs_only)
			.into_iter()
			.map(|m| {
				let mut style = Style::new();
				let mut name = m.name;
				if m.is_dir {
					style = style.fg(Color::Blue).bold();
					name.push('/');
				}
				Suggestion {
					value: super::words::escape(&m.text),
					display_override: Some(name),
					style: Some(style),
					span,
					append_whitespace: at_end && !m.is_dir,
					..Default::default()
				}
			})
			.collect()
	}
}

/// The name carapace knows a command by: `/usr/bin/git` → `git`, `cargo.exe` → `cargo`.
fn command_key(word: &str) -> String {
	let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
	if cfg!(windows)
		&& let Some(dot) = name.rfind('.')
		&& executable_extensions().contains(&name[dot..].to_ascii_uppercase())
	{
		return name[..dot].to_owned();
	}
	name.to_owned()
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
pub(super) fn executable_extensions() -> &'static [String] {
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
		let mut completer = ShellCompleter::new(
			Arc::new(Mutex::new(shell)),
			Default::default(),
			rt.handle().clone(),
		);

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

	/// Runs only where carapace is on `PATH`.
	#[test]
	fn completes_through_carapace() {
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
		let commands = SharedCommands::default();
		crate::completion::commands::refresh(&commands, &std::env::var("PATH").unwrap_or_default());
		let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
		while commands.read().unwrap().all().next().is_none() && std::time::Instant::now() < deadline {
			std::thread::sleep(std::time::Duration::from_millis(20));
		}
		if commands.read().unwrap().carapace().is_none() {
			eprintln!("carapace not on PATH; skipped");
			return;
		}
		let mut completer = ShellCompleter::new(Arc::new(Mutex::new(shell)), commands, rt.handle().clone());
		let line = "sudo cargo build --rel";
		let CompletionResult::Fresh { suggestions, .. } = completer.complete(line, line.len()) else {
			panic!("expected fresh results");
		};
		let release = suggestions.iter().find(|s| s.value == "--release").expect("--release");
		assert_eq!(release.span, Span { start: 17, end: 22 });
		assert!(release.description.is_some() && release.append_whitespace);

		// carapace has nothing for plain files here, so brush takes over.
		let line = "cargo build sr";
		let CompletionResult::Fresh { suggestions, .. } = completer.complete(line, line.len()) else {
			panic!("expected fresh results");
		};
		assert!(suggestions.iter().any(|s| s.value == "src/"), "{suggestions:?}");
	}
}
