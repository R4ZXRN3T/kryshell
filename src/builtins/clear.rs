//! `clear [-x]`: clears the screen like ncurses' `clear`, including the scrollback.
//!
//! BusyBox's `clear` only sends `ESC[H ESC[J`, which Windows Terminal (and others)
//! implement by scrolling the old contents into the scrollback. The ncurses version
//! adds `ESC[3J` to erase the scrollback as well.

use brush_core::builtins::{Builtin, ContentOptions, ContentType, Invocation, ParseArgs, UsageError};
use brush_core::{ExecutionContext, ExecutionResult, ShellExtensions};
use std::io::Write;

/// Cursor home, erase screen.
const CLEAR_SCREEN: &str = "\x1b[H\x1b[2J";
/// Erase scrollback.
const CLEAR_SCROLLBACK: &str = "\x1b[3J";

pub struct Clear {
	keep_scrollback: bool,
}

impl ParseArgs for Clear {
	fn content(name: &str, content_type: ContentType, _options: &ContentOptions) -> Result<String, brush_core::Error> {
		Ok(match content_type {
			ContentType::ShortDescription => format!("{name} - clear the terminal screen\n"),
			ContentType::ShortUsage => format!("{name}: {name} [-x]\n"),
			_ => format!(
				"{name}: {name} [-x]\n    Clear the screen and its scrollback.\n\n    Options:\n      -x\tdo not clear the scrollback\n"
			),
		})
	}

	fn parse(invocation: Invocation<'_>) -> Result<Self, UsageError> {
		let mut keep_scrollback = false;
		for arg in invocation.args() {
			match arg.to_string().as_str() {
				"-x" => keep_scrollback = true,
				other => return Err(UsageError::new(format!("invalid argument: {other}"))),
			}
		}
		Ok(Self { keep_scrollback })
	}
}

impl<SE: ShellExtensions> Builtin<SE> for Clear {
	type Error = brush_core::Error;

	async fn execute(self, context: ExecutionContext<'_, SE>) -> Result<ExecutionResult, Self::Error> {
		let mut out = context.stdout();
		let sequence = if self.keep_scrollback {
			CLEAR_SCREEN.to_owned()
		} else {
			format!("{CLEAR_SCREEN}{CLEAR_SCROLLBACK}")
		};
		out.write_all(sequence.as_bytes())?;
		out.flush()?;
		Ok(ExecutionResult::success())
	}
}
