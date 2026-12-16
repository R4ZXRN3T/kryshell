//! The interactive loop: reedline for editing, brush for running.

use crate::completion::commands::SharedCommands;
use crate::completion::completer::{SharedShell, ShellCompleter};
use crate::completion::hinter::KrshHinter;
use crate::completion::menu::{PreviewMenu, PreviewRange, RepaintSlot};
use crate::completion::{SharedSuggestState, SuggestState};
use crate::cursor::{self, Cursor, Shape};
use crate::files::history::{Format, History, HistoryEntry};
use crate::fscache::FsCache;
use crate::highlight::{HighlightState, KrshHighlighter, SharedHighlightState};
use crate::prompt::{KrshPrompt, PromptContext};
use crate::shell::Shell;
use crate::terminal::Integration;
use brush_parser::{ParseError, ParserOptions};
use reedline::{
	ColumnarMenu, EditCommand, Emacs, FileBackedHistory, HistoryItem, InputMode, KeyCode, KeyModifiers, Keybindings,
	MenuBuilder, Osc133Markers, Reedline, ReedlineEvent, ReedlineMenu, Signal, ValidationResult, Validator,
	default_emacs_keybindings,
};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;

/// How many past commands are offered for up-arrow / Ctrl-R.
const EDITOR_HISTORY_SIZE: usize = 10_000;

/// Name of the Tab completion menu.
const COMPLETION_MENU: &str = "completion_menu";

/// Exit status bash reports for an interrupted prompt.
const INTERRUPTED: u8 = 130;

pub fn run(rt: &Runtime, shell: Shell, session_id: &str) -> u8 {
	let history = crate::files::paths::default_history_file().and_then(|p| History::open(p, Format::Jsonl).ok());
	let past = history.as_ref().and_then(|h| h.load().ok()).unwrap_or_default();

	// PATH is scanned in the background, so the first prompt doesn't wait for it.
	let commands = SharedCommands::default();
	refresh_commands(&commands, &shell);
	// Highlighting and suggestions look at the file system in the background,
	// so typing doesn't wait for slow disks; the line is repainted with the answers.
	let repaint = RepaintSlot::default();
	let fs = FsCache::new(repaint.clone());
	let suggest_state: SharedSuggestState = Arc::new(std::sync::Mutex::new(SuggestState::new(
		etcetera::home_dir().ok(),
		commands.clone(),
		fs.clone(),
	)));
	if let Ok(mut state) = suggest_state.lock() {
		for entry in &past {
			state.push(entry.cmd.clone(), entry.cwd.clone(), entry.exit);
		}
	}

	let highlight_state: SharedHighlightState = Arc::new(std::sync::Mutex::new(HighlightState::new(fs)));
	if let Ok(mut state) = highlight_state.lock() {
		// Before building the editor: the completion menu takes its colors once.
		state.refresh(&shell);
	}

	let host = gethostname::gethostname().to_string_lossy().into_owned();
	let integration = Integration::new(shell.env_str(crate::terminal::VAR).as_deref(), &host);

	let parser_options = shell.parser_options();
	// Shared with the Tab completer, which runs while reedline reads input.
	let shell: SharedShell = Arc::new(tokio::sync::Mutex::new(shell));
	let mut editor = build_editor(
		rt,
		&shell,
		&commands,
		&suggest_state,
		&highlight_state,
		parser_options,
		&past,
		&repaint,
	)
	// Prompt start / input start (OSC 133 A and B); see `crate::terminal`.
	.with_semantic_markers(integration.enabled().then(Osc133Markers::boxed));
	drop(past);

	let mut last_duration: Option<Duration> = None;
	// Declared after the editor, so it's dropped first and the terminal gets its
	// default cursor back when the shell exits.
	let mut cursor = Cursor::default();

	loop {
		let (prompt, edit_cursor, run_cursor) = {
			let mut shell = shell.blocking_lock();
			crate::utils::sync(&mut shell);
			let _ = shell.check_for_completed_jobs();
			let posix = crate::posix::enabled(&shell);
			if !posix && let Some(exit) = rt.block_on(run_prompt_command(&mut shell)) {
				return exit;
			}
			refresh_commands(&commands, &shell);
			let mut autosuggestion = None;
			if let Ok(mut state) = highlight_state.lock() {
				state.refresh(&shell);
				editor = editor.with_visual_selection_style(state.theme().selection());
				autosuggestion = Some(state.theme().autosuggestion());
			}
			if let Ok(mut state) = suggest_state.lock() {
				state.cwd = shell.working_dir().to_path_buf();
				state.style = autosuggestion.unwrap_or_default();
			}

			let style = shell.env_str("KRYSHELL_PROMPT").map(|s| s.into_owned());
			let username = shell
				.env_str(if cfg!(windows) { "USERNAME" } else { "USER" })
				.map(|s| s.into_owned());
			let cwd = shell.working_dir().to_string_lossy().into_owned();
			integration.prompt(&cwd, shell.env_str("HOME").as_deref());
			let env = exported_env(&shell);
			let prompt = if posix {
				rt.block_on(posix_prompt(&mut shell))
			} else {
				KrshPrompt::new(&PromptContext {
					style: style.as_deref(),
					username: username.as_deref(),
					cwd: &cwd,
					env: &env,
					last_status: shell.last_exit_status(),
					session_id,
					last_duration,
				})
			};
			let edit_cursor = cursor::configured(shell.env_str(cursor::EDIT_VAR).as_deref(), Shape::BLINKING_BAR);
			let run_cursor = cursor::configured(shell.env_str(cursor::RUN_VAR).as_deref(), Shape::DEFAULT);
			(prompt, edit_cursor, run_cursor)
		};

		cursor.set(edit_cursor);

		let read = loop {
			match editor.read_line(&prompt) {
				// A key binding that needs the shell (see `crate::editing`); the
				// line is kept and reading resumes where it was.
				Ok(Signal::HostCommand(command)) => {
					crate::editing::handle(&mut editor, &command);
				}
				other => break other,
			}
		};

		let line = match read {
			Ok(Signal::Success(line)) => line,
			Ok(Signal::CtrlC(_)) => {
				shell.blocking_lock().set_last_exit_status(INTERRUPTED);
				continue;
			}
			Ok(Signal::CtrlD) => return shell.blocking_lock().last_exit_status(),
			Ok(_) => continue,
			Err(err) => {
				eprintln!("kryshell: cannot read input: {err}");
				return 1;
			}
		};
		if line.trim().is_empty() {
			continue;
		}

		let mut shell = shell.blocking_lock();
		let mut entry = HistoryEntry::new(line.clone());
		// The directory the command was typed in (what suggestions rank by).
		entry.cwd = Some(shell.working_dir().to_string_lossy().into_owned());
		let started = Instant::now();
		let line_count = line.lines().count().max(1);

		let params = shell.default_exec_params();
		let source_info = brush_core::SourceInfo::from("main");
		// Like fish's `fish_preexec`: only when a command actually runs.
		cursor.set(run_cursor);
		integration.command_start(&line);
		let result = rt.block_on(run_line(&mut shell, line, &source_info, &params));
		shell.increment_interactive_line_offset(line_count);

		let exit_requested = match result {
			Ok(result) => result.is_exit(),
			Err(err) => {
				let mut stderr = shell.stderr();
				let _ = shell.display_error(&mut stderr, &err);
				false
			}
		};

		integration.command_end(shell.last_exit_status());

		let elapsed = started.elapsed();
		last_duration = Some(elapsed);
		entry.dur = Some(elapsed.as_millis() as u64);
		entry.exit = Some(i32::from(shell.last_exit_status()));
		entry.host = Some(host.clone());
		entry.sid = Some(session_id.to_owned());
		if let Ok(mut state) = suggest_state.lock() {
			state.push(entry.cmd.clone(), entry.cwd.clone(), entry.exit);
		}
		if let Some(history) = &history {
			let _ = history.append(&entry);
		}

		if exit_requested {
			return shell.last_exit_status();
		}
	}
}

/// Brings the command names suggestions use up to date (rescanning `PATH`
/// in the background only if it changed).
fn refresh_commands(commands: &SharedCommands, shell: &Shell) {
	let path = shell.env_str("PATH").map(|p| p.into_owned()).unwrap_or_default();
	crate::completion::commands::refresh(commands, &path);
	let internal: Vec<String> = shell
		.builtins()
		.iter()
		.filter(|(_, b)| b.is_enabled())
		.map(|(name, _)| name.to_owned())
		.chain(shell.funcs().iter().map(|(name, _)| name.clone()))
		.chain(shell.aliases().keys().cloned())
		.collect();
	if let Ok(mut commands) = commands.write() {
		commands.set_internal(internal);
	}
}

#[allow(clippy::too_many_arguments)]
fn build_editor(
	rt: &Runtime,
	shell: &SharedShell,
	commands: &SharedCommands,
	suggest_state: &SharedSuggestState,
	highlight_state: &SharedHighlightState,
	parser_options: ParserOptions,
	past: &[HistoryEntry],
	repaint: &RepaintSlot,
) -> Reedline {
	let menu = ColumnarMenu::default()
		.with_name(COMPLETION_MENU)
		.with_marker("")
		.with_columns(10)
		.with_selected_text_style(search_match_style(highlight_state))
		// Completion sees the whole line, like readline: words after the cursor
		// stay visible to completion functions.
		.with_input_mode(InputMode::FullBuffer);
	// Tab shows the selected completion in the line; see `crate::completion::menu`.
	let preview = PreviewRange::default();
	let menu = PreviewMenu::new(menu, preview.clone(), repaint.clone());

	let mut editor = Reedline::create()
		.with_validator(Box::new(BashValidator {
			options: parser_options,
		}))
		.with_history(Box::new(editor_history(past)))
		.with_hinter(Box::new(KrshHinter::new(suggest_state.clone())))
		.with_highlighter(Box::new(KrshHighlighter::new(highlight_state.clone(), preview)))
		.with_completer(Box::new(ShellCompleter::new(
			shell.clone(),
			commands.clone(),
			rt.handle().clone(),
		)))
		.with_quick_completions(true)
		// The first Tab shows the first completion instead (Esc puts back what was typed).
		.with_partial_completions(false)
		.with_menu(ReedlineMenu::EngineCompleter(Box::new(menu)))
		.with_edit_mode(Box::new(Emacs::new(keybindings())))
		.use_bracketed_paste(true);
	let _ = repaint.set(editor.repaint_signal());
	// crossterm has no bracketed paste on Windows, so a paste arrives as key
	// presses; tell it from typing by timing instead. Elsewhere bracketed paste
	// works (and the timing fallback can stall large pastes, see reedline docs).
	if cfg!(windows) {
		editor.with_paste_burst(Arc::new(crate::paste::PasteDetector::default()))
	} else {
		editor
	}
}

fn search_match_style(state: &SharedHighlightState) -> nu_ansi_term::Style {
	state.lock().map(|s| s.theme().search_match()).unwrap_or_default()
}

/// reedline's emacs bindings (→ / End / Ctrl-E accept a suggestion, Ctrl-→ one
/// word of it), plus Tab / Shift-Tab for the completion menu.
fn keybindings() -> Keybindings {
	let mut keys = default_emacs_keybindings();
	keys.add_binding(
		KeyModifiers::NONE,
		KeyCode::Tab,
		ReedlineEvent::UntilFound(vec![
			ReedlineEvent::Menu(COMPLETION_MENU.to_owned()),
			ReedlineEvent::MenuNext,
			ReedlineEvent::Edit(vec![EditCommand::Complete]),
		]),
	);
	keys.add_binding(KeyModifiers::SHIFT, KeyCode::BackTab, ReedlineEvent::MenuPrevious);

	// Ctrl-Backspace deletes a word (`foo/bar-baz` → `foo/bar-`). Most terminals
	// send Ctrl-Backspace as Ctrl-H (^H), so that is bound too, like in fish.
	let backspace_word = ReedlineEvent::Edit(vec![EditCommand::BackspaceWord]);
	keys.add_binding(KeyModifiers::CONTROL, KeyCode::Backspace, backspace_word.clone());
	keys.add_binding(KeyModifiers::CONTROL, KeyCode::Char('h'), backspace_word);
	// Alt-Backspace deletes a whole shell argument (`ls "my dir"/x` → `ls `).
	keys.add_binding(
		KeyModifiers::ALT,
		KeyCode::Backspace,
		crate::editing::backspace_argument(),
	);
	keys
}

/// Seeds reedline's in-memory history (up-arrow, Ctrl-R) from the kryshell history
/// file. kryshell keeps writing the file itself, since it stores more than reedline.
fn editor_history(past: &[HistoryEntry]) -> FileBackedHistory {
	let mut editor_history =
		FileBackedHistory::new(EDITOR_HISTORY_SIZE).expect("history capacity is a valid, nonzero constant");
	let skip = past.len().saturating_sub(EDITOR_HISTORY_SIZE);
	for entry in &past[skip..] {
		let _ = reedline::History::save(&mut editor_history, HistoryItem::from_command_line(entry.cmd.clone()));
	}
	editor_history
}

/// The environment a command run by the shell would get: its exported variables
/// (arrays aren't exported, like in bash).
pub(crate) fn exported_env(shell: &Shell) -> Vec<(String, String)> {
	shell
		.env()
		.iter_exported()
		.filter_map(|(name, var)| match var.resolve_value(shell) {
			brush_core::ShellValue::String(value) => Some((name.clone(), value)),
			_ => None,
		})
		.collect()
}

/// Runs one line of input, with aliases expanded the way bash does (see [`crate::alias`]).
async fn run_line(
	shell: &mut Shell,
	line: String,
	source_info: &brush_core::SourceInfo,
	params: &brush_core::ExecutionParameters,
) -> Result<brush_core::ExecutionResult, brush_core::Error> {
	if !crate::alias::enabled(shell) {
		return shell.run_string(line, source_info, params).await;
	}
	let line = crate::alias::expand(&line, shell.aliases(), &shell.parser_options());
	// The line is already expanded; brush's own expansion would expand it again.
	let suspended = crate::alias::suspend(shell);
	let result = shell.run_string(line, source_info, params).await;
	crate::alias::resume(shell, suspended);
	result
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

/// `$PS1` and `$PS2`, expanded, for POSIX mode.
async fn posix_prompt(shell: &mut Shell) -> KrshPrompt {
	let left = shell.compose_prompt().await;
	let left = or_report(shell, left);
	let continuation = shell.compose_continuation_prompt().await;
	let continuation = or_report(shell, continuation);
	KrshPrompt::from_parts(left, continuation)
}

/// The prompt, or an empty one after printing why it couldn't be expanded.
fn or_report(shell: &Shell, prompt: Result<String, brush_core::Error>) -> String {
	prompt.unwrap_or_else(|err| {
		let _ = shell.display_error(&mut shell.stderr(), &err);
		String::new()
	})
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
