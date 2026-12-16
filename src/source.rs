//! Sourcing files the way bash does: one complete command at a time.
//!
//! brush parses a whole file before running any of it, so an alias defined in a
//! file can't be used further down in it (its text is only spliced in as words at
//! run time, see [`crate::alias`]). Bash reads and runs a sourced file command by
//! command, expanding aliases as it reads, so later commands see the aliases
//! earlier ones defined. kryshell does the same, both for its startup files and
//! for the `source` / `.` builtins.
//!
//! Each chunk runs as its own sourced program (with the file's name and the
//! right line numbers). A `return` in a chunk ends the whole file: every chunk
//! ends in a call to [`ChunkDone`], so a chunk that didn't reach it returned early.

use brush_core::builtins::{Builtin, ContentOptions, ContentType, Invocation, ParseArgs, UsageError};
use brush_core::{ExecutionContext, ExecutionParameters, ExecutionResult, Shell, ShellExtensions, SourceInfo};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Name of the builtin that marks the end of a chunk.
pub const CHUNK_DONE: &str = "__kryshell_chunk_done";

/// Exit status bash uses for a syntax error in a sourced file.
const SYNTAX_ERROR: u8 = 2;

/// Reads and sources `path` (relative to the shell's working directory).
/// Windows (CRLF) line endings are accepted.
pub async fn source_file<SE: ShellExtensions>(
	shell: &mut Shell<SE>,
	path: &Path,
	args: &[String],
	params: &ExecutionParameters,
) -> Result<ExecutionResult, brush_core::Error> {
	let full_path = shell.working_dir().join(path);
	if full_path.is_dir() {
		return Err(brush_core::ErrorKind::FailedSourcingFile(
			path.to_owned(),
			std::io::Error::from(std::io::ErrorKind::IsADirectory),
		)
		.into());
	}
	let bytes = std::fs::read(&full_path)
		.map_err(|err| brush_core::Error::from(brush_core::ErrorKind::FailedSourcingFile(path.to_owned(), err)))?;
	let text = crate::files::config::normalize_line_endings(&String::from_utf8_lossy(&bytes));
	source_text(shell, &text, &SourceInfo::from(path.to_path_buf()), args, params).await
}

/// Sources `text`, one complete command at a time.
pub async fn source_text<SE: ShellExtensions>(
	shell: &mut Shell<SE>,
	text: &str,
	source_info: &SourceInfo,
	args: &[String],
	params: &ExecutionParameters,
) -> Result<ExecutionResult, brush_core::Error> {
	if shell.builtins().get(CHUNK_DONE).is_none() {
		shell
			.builtins_mut()
			.register(CHUNK_DONE, brush_core::builtins::Registration::of::<ChunkDone>());
	}
	let suspended = crate::alias::suspend(shell);
	let result = run_chunks(shell, text, source_info, args, params).await;
	crate::alias::resume(shell, suspended);
	result
}

async fn run_chunks<SE: ShellExtensions>(
	shell: &mut Shell<SE>,
	text: &str,
	source_info: &SourceInfo,
	args: &[String],
	params: &ExecutionParameters,
) -> Result<ExecutionResult, brush_core::Error> {
	let mut result = ExecutionResult::success();
	let mut lines = text.split_inclusive('\n').peekable();
	let mut line_number = 0;

	while lines.peek().is_some() {
		// Collect lines until they form complete commands (or the input ends).
		let first_line = line_number;
		let mut chunk = String::new();
		for line in lines.by_ref() {
			chunk.push_str(line);
			line_number += 1;
			if !crate::repl::needs_more_input(chunk.trim_end_matches('\n'), &shell.parser_options()) {
				break;
			}
		}
		if chunk.trim().is_empty() {
			continue;
		}

		// Checked per command: `shopt -u expand_aliases` affects the commands after it.
		let chunk = if crate::alias::enabled(shell) {
			crate::alias::expand(&chunk, shell.aliases(), &shell.parser_options())
		} else {
			chunk
		};
		let id = next_chunk_id();
		// Leading newlines keep line numbers ($LINENO, errors) those of the file.
		let program_text = format!("{}{chunk}\n{CHUNK_DONE} {id}\n", "\n".repeat(first_line));
		let program = match shell.parse_string(program_text) {
			Ok(program) => program,
			Err(err) => {
				// Like bash, a syntax error ends the file.
				let err = brush_core::Error::from(brush_core::ErrorKind::ParseError(err, source_info.clone()));
				let _ = shell.display_error(&mut params.stderr(shell), &err);
				shell.set_last_exit_status(SYNTAX_ERROR);
				return Ok(ExecutionResult::new(SYNTAX_ERROR));
			}
		};

		result = shell
			.source_program(&program, source_info, args.iter().cloned(), params)
			.await?;
		if result.is_exit() {
			return Ok(result);
		}

		match shell.builtin_state::<ChunkState>().copied() {
			// The chunk ran to its end; hide the marker's own status.
			Some(ChunkState { id: done, status }) if done == id => {
				shell.set_last_exit_status(status);
				result = ExecutionResult::new(status);
			}
			// It ended early: `return`.
			_ => return Ok(ExecutionResult::new(shell.last_exit_status())),
		}
	}
	Ok(result)
}

fn next_chunk_id() -> u64 {
	static NEXT: AtomicU64 = AtomicU64::new(1);
	NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The last chunk that ran to its end, and the status it ended with.
#[derive(Clone, Copy)]
struct ChunkState {
	id: u64,
	status: u8,
}

/// `__kryshell_chunk_done ID`: appended to every chunk (see the module docs).
pub struct ChunkDone {
	id: u64,
}

impl ParseArgs for ChunkDone {
	fn content(name: &str, _content_type: ContentType, _options: &ContentOptions) -> Result<String, brush_core::Error> {
		Ok(format!("{name}: used internally by kryshell when sourcing files\n"))
	}

	fn parse(invocation: Invocation<'_>) -> Result<Self, UsageError> {
		let id = invocation
			.args()
			.first()
			.and_then(|arg| arg.to_string().parse().ok())
			.ok_or_else(|| UsageError::new("missing chunk id".to_owned()))?;
		Ok(Self { id })
	}
}

impl<SE: ShellExtensions> Builtin<SE> for ChunkDone {
	type Error = brush_core::Error;

	async fn execute(self, context: ExecutionContext<'_, SE>) -> Result<ExecutionResult, Self::Error> {
		let status = context.shell.last_exit_status();
		context.shell.set_builtin_state(ChunkState { id: self.id, status });
		Ok(ExecutionResult::success())
	}
}

/// `source FILE [ARGS…]` / `. FILE [ARGS…]`, sourced with [`source_file`].
pub struct Source {
	path: PathBuf,
	args: Vec<String>,
}

impl ParseArgs for Source {
	fn content(name: &str, content_type: ContentType, _options: &ContentOptions) -> Result<String, brush_core::Error> {
		Ok(match content_type {
			ContentType::ShortDescription => format!("{name} - execute commands from a file in the current shell\n"),
			ContentType::ShortUsage => format!("{name}: {name} filename [arguments]\n"),
			_ => format!(
				"{name}: {name} filename [arguments]\n    Read and execute commands from FILENAME in the current shell.\n    \
				 ARGUMENTS become the positional parameters while FILENAME runs.\n"
			),
		})
	}

	fn parse(invocation: Invocation<'_>) -> Result<Self, UsageError> {
		let mut args = invocation.args().iter().map(|arg| arg.to_string()).peekable();
		if args.peek().is_some_and(|arg| arg == "--") {
			args.next();
		}
		let path = args
			.next()
			.ok_or_else(|| UsageError::new("filename argument required".to_owned()))?;
		Ok(Self {
			path: PathBuf::from(path),
			args: args.collect(),
		})
	}
}

impl<SE: ShellExtensions> Builtin<SE> for Source {
	type Error = brush_core::Error;

	async fn execute(self, context: ExecutionContext<'_, SE>) -> Result<ExecutionResult, Self::Error> {
		let path = resolve(context.shell, &self.path)?;
		source_file(context.shell, &path, &self.args, &context.params).await
	}
}

/// Finds the file `. NAME` means. In POSIX mode a name without a slash is looked
/// up in `PATH` only (it need not be executable), as POSIX requires; otherwise
/// it is relative to the working directory.
fn resolve<SE: ShellExtensions>(shell: &Shell<SE>, path: &Path) -> Result<PathBuf, brush_core::Error> {
	let has_slash = path.to_string_lossy().contains(['/', std::path::MAIN_SEPARATOR]);
	if has_slash || !crate::posix::enabled(shell) {
		return Ok(path.to_owned());
	}
	let search_path = shell.env_str("PATH").map(|p| p.into_owned()).unwrap_or_default();
	std::env::split_paths(&search_path)
		.filter(|dir| !dir.as_os_str().is_empty())
		.map(|dir| shell.working_dir().join(dir).join(path))
		.find(|candidate| candidate.is_file())
		.ok_or_else(|| {
			brush_core::ErrorKind::FailedSourcingFile(
				path.to_owned(),
				std::io::Error::from(std::io::ErrorKind::NotFound),
			)
			.into()
		})
}

#[cfg(test)]
mod tests {
	use super::*;
	use brush_builtins::ShellBuilderExt as _;
	use brush_core::builtins::Registration;

	async fn shell() -> brush_core::Shell {
		let mut shell = brush_core::Shell::builder()
			.interactive(false)
			.default_builtins(brush_builtins::BuiltinSet::BashMode)
			.builtin("source", Registration::of::<Source>().special())
			.builtin(".", Registration::of::<Source>().special())
			.build()
			.await
			.unwrap();
		crate::builtins::shopt::install(&mut shell);
		shell.options_mut().expand_aliases = true;
		shell
	}

	async fn source(shell: &mut brush_core::Shell, text: &str) -> u8 {
		let params = shell.default_exec_params();
		let info = SourceInfo::from("test");
		let _ = source_text(shell, text, &info, &[], &params).await.unwrap();
		shell.last_exit_status()
	}

	fn var(shell: &brush_core::Shell, name: &str) -> Option<String> {
		shell.env_str(name).map(|v| v.into_owned())
	}

	#[tokio::test]
	async fn aliases_from_earlier_lines_are_expanded() {
		let mut shell = shell().await;
		source(
			&mut shell,
			"alias both='A=1 && B=2'\nboth\nalias c='C=$A$B'\nif true; then c; fi\n",
		)
		.await;
		assert_eq!(var(&shell, "A").as_deref(), Some("1"));
		assert_eq!(var(&shell, "B").as_deref(), Some("2"));
		assert_eq!(var(&shell, "C").as_deref(), Some("12"));
		assert!(shell.options().expand_aliases, "expansion must be switched back on");
	}

	#[tokio::test]
	async fn aliases_defined_inside_a_compound_command_apply_after_it() {
		let mut shell = shell().await;
		let status = source(&mut shell, "{\n  alias s='X=in'\n  s 2>/dev/null\n}\ns\n").await;
		assert_eq!(var(&shell, "X").as_deref(), Some("in"));
		assert_eq!(status, 0);
	}

	#[tokio::test]
	async fn return_ends_the_file_with_its_status() {
		let mut shell = shell().await;
		let status = source(&mut shell, "A=1\ntrue && return 3\nA=2\n").await;
		assert_eq!(status, 3);
		assert_eq!(var(&shell, "A").as_deref(), Some("1"));
	}

	#[tokio::test]
	async fn statuses_carry_over_between_commands() {
		let mut shell = shell().await;
		assert_eq!(source(&mut shell, "false\nS=$?\n").await, 0);
		assert_eq!(var(&shell, "S").as_deref(), Some("1"));
		assert_eq!(source(&mut shell, "true\nfalse\n").await, 1);
	}

	#[tokio::test]
	async fn syntax_error_ends_the_file() {
		let mut shell = shell().await;
		let status = source(&mut shell, "A=1\nfi\nA=2\n").await;
		assert_eq!(status, SYNTAX_ERROR);
		assert_eq!(var(&shell, "A").as_deref(), Some("1"));
	}

	#[tokio::test]
	async fn line_numbers_are_those_of_the_file() {
		let mut shell = shell().await;
		source(&mut shell, "A=1\n\nif true; then\n  L=$LINENO\nfi\n").await;
		assert_eq!(var(&shell, "L").as_deref(), Some("4"));
	}

	#[tokio::test]
	async fn shopt_sees_and_changes_the_real_setting() {
		let mut shell = shell().await;
		source(
			&mut shell,
			"shopt -q expand_aliases && ON=1\nshopt -u expand_aliases\nalias a='A=1'\na 2>/dev/null\n",
		)
		.await;
		assert_eq!(var(&shell, "ON").as_deref(), Some("1"));
		assert_eq!(var(&shell, "A"), None);
		assert!(!shell.options().expand_aliases);
	}
}
