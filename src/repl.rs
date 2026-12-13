//! The interactive loop: reedline for editing, brush for running.

use crate::files::history::{Format, History, HistoryEntry};
use crate::prompt::{KrshPrompt, PromptContext};
use crate::shell::Shell;
use brush_parser::{ParseError, ParserOptions};
use reedline::{FileBackedHistory, HistoryItem, Reedline, Signal, ValidationResult, Validator};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;

/// How many past commands are offered for up-arrow / Ctrl-R.
const EDITOR_HISTORY_SIZE: usize = 10_000;

/// Exit status bash reports for an interrupted prompt.
const INTERRUPTED: u8 = 130;

pub fn run(rt: &Runtime, shell: &mut Shell, session_id: &str) -> u8 {
	let history = crate::files::paths::default_history_file().and_then(|p| History::open(p, Format::Jsonl).ok());
	let mut editor = Reedline::create()
		.with_validator(Box::new(BashValidator {
			options: shell.parser_options(),
		}))
		.with_history(Box::new(editor_history(history.as_ref())));

	let host = gethostname::gethostname().to_string_lossy().into_owned();
	let mut last_duration: Option<Duration> = None;

	loop {
		crate::utils::sync(shell);
		let _ = shell.check_for_completed_jobs();
		if let Some(exit) = rt.block_on(run_prompt_command(shell)) {
			return exit;
		}

		let prompt = {
			let style = shell.env_str("KRYSHELL_PROMPT").map(|s| s.into_owned());
			let username = shell
				.env_str(if cfg!(windows) { "USERNAME" } else { "USER" })
				.map(|s| s.into_owned());
			let cwd = shell.working_dir().to_string_lossy().into_owned();
			KrshPrompt::new(&PromptContext {
				style: style.as_deref(),
				username: username.as_deref(),
				cwd: &cwd,
				last_status: shell.last_exit_status(),
				session_id,
				last_duration,
			})
		};

		let line = match editor.read_line(&prompt) {
			Ok(Signal::Success(line)) => line,
			Ok(Signal::CtrlC(_)) => {
				shell.set_last_exit_status(INTERRUPTED);
				continue;
			}
			Ok(Signal::CtrlD) => return shell.last_exit_status(),
			Ok(_) => continue,
			Err(err) => {
				eprintln!("kryshell: cannot read input: {err}");
				return 1;
			}
		};
		if line.trim().is_empty() {
			continue;
		}

		let mut entry = HistoryEntry::new(line.clone());
		let started = Instant::now();
		let line_count = line.lines().count().max(1);

		let params = shell.default_exec_params();
		let source_info = brush_core::SourceInfo::from("main");
		let result = rt.block_on(shell.run_string(line, &source_info, &params));
		shell.increment_interactive_line_offset(line_count);

		let exit_requested = match result {
			Ok(result) => result.is_exit(),
			Err(err) => {
				let mut stderr = shell.stderr();
				let _ = shell.display_error(&mut stderr, &err);
				false
			}
		};

		let elapsed = started.elapsed();
		last_duration = Some(elapsed);
		if let Some(history) = &history {
			entry.dur = Some(elapsed.as_millis() as u64);
			entry.exit = Some(i32::from(shell.last_exit_status()));
			entry.cwd = Some(shell.working_dir().to_string_lossy().into_owned());
			entry.host = Some(host.clone());
			entry.sid = Some(session_id.to_owned());
			let _ = history.append(&entry);
		}

		if exit_requested {
			return shell.last_exit_status();
		}
	}
}

/// Seeds reedline's in-memory history from the kryshell history file. kryshell
/// keeps writing the file itself, since it stores more than reedline knows about.
fn editor_history(history: Option<&History>) -> FileBackedHistory {
	let mut editor_history =
		FileBackedHistory::new(EDITOR_HISTORY_SIZE).expect("history capacity is a valid, nonzero constant");
	let entries = history.and_then(|h| h.load().ok()).unwrap_or_default();
	let skip = entries.len().saturating_sub(EDITOR_HISTORY_SIZE);
	for entry in entries.into_iter().skip(skip) {
		let _ = reedline::History::save(&mut editor_history, HistoryItem::from_command_line(entry.cmd));
	}
	editor_history
}

/// Runs `$PROMPT_COMMAND`, like bash does before each prompt.
/// Returns an exit code if it asked the shell to exit.
async fn run_prompt_command(shell: &mut Shell) -> Option<u8> {
	let command = shell.env_str("PROMPT_COMMAND")?.into_owned();
	if command.trim().is_empty() {
		return None;
	}
	let saved = shell.save_command_status();
	let params = shell.default_exec_params();
	let source_info = brush_core::SourceInfo::from("PROMPT_COMMAND");
	match shell.run_string(command, &source_info, &params).await {
		Ok(result) if result.is_exit() => return Some(shell.last_exit_status()),
		Ok(_) => {}
		Err(err) => {
			let mut stderr = shell.stderr();
			let _ = shell.display_error(&mut stderr, &err);
		}
	}
	shell.restore_command_status(saved);
	None
}

/// Tells reedline whether Enter should run the buffer or start a new line.
struct BashValidator {
	options: ParserOptions,
}

impl Validator for BashValidator {
	fn validate(&self, line: &str) -> ValidationResult {
		if needs_more_input(line, &self.options) {
			ValidationResult::Incomplete
		} else {
			ValidationResult::Complete
		}
	}
}

/// Whether `input` is an unfinished program (open quote, heredoc, `if` without
/// `fi`, trailing `|` or `&&`, line continuation, …).
pub fn needs_more_input(input: &str, options: &ParserOptions) -> bool {
	let input = format!("{input}\n");
	match parse(&input, options) {
		Err(ParseError::Tokenizing { inner, .. }) if inner.is_incomplete() => true,
		Err(ParseError::ParsingAtEndOfInput) => true,
		Err(_) => false,
		// A trailing backslash-newline is silently dropped at end of input; check
		// whether it really was a line continuation.
		Ok(()) => {
			let truncated = &input[..input.len() - 1];
			truncated.ends_with('\\')
				&& matches!(
					parse(truncated, options),
					Err(ParseError::Tokenizing { inner, .. }) if inner.is_incomplete()
				)
		}
	}
}

fn parse(input: &str, options: &ParserOptions) -> Result<(), ParseError> {
	brush_parser::Parser::new(std::io::Cursor::new(input), options)
		.parse_program()
		.map(drop)
}

#[cfg(test)]
mod tests {
	use super::needs_more_input;
	use brush_parser::ParserOptions;

	fn incomplete(s: &str) -> bool {
		needs_more_input(s, &ParserOptions::default())
	}

	#[test]
	fn complete_inputs() {
		for s in [
			"echo hi",
			"ls | wc -l",
			"a && b",
			"echo 'x'",
			"for i in 1 2; do echo $i; done",
			"",
		] {
			assert!(!incomplete(s), "{s:?} should be complete");
		}
	}

	#[test]
	fn incomplete_inputs() {
		for s in [
			"echo 'abc",
			"echo \"abc",
			"ls |",
			"true &&",
			"if true; then",
			"for i in 1 2; do",
			"cat <<EOF\nline",
			"echo a \\",
			"f() {",
			"echo $(date",
		] {
			assert!(incomplete(s), "{s:?} should be incomplete");
		}
	}

	#[test]
	fn syntax_errors_are_not_incomplete() {
		assert!(!incomplete("echo )"));
		assert!(!incomplete("fi"));
	}
}
