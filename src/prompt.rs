use reedline::{Color, PromptEditMode, PromptHistorySearch, PromptHistorySearchStatus};
use std::borrow::Cow;
use std::process::{Command, Stdio};
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

/// Everything the prompt needs, snapshotted from the shell before each read.
pub struct PromptContext<'a> {
	/// `KRYSHELL_PROMPT` (e.g. `starship`).
	pub style: Option<&'a str>,
	pub username: Option<&'a str>,
	pub cwd: &'a str,
	/// The shell's exported variables: what any command it runs would see.
	pub env: &'a [(String, String)],
	pub last_status: u8,
	pub session_id: &'a str,
	pub last_duration: Option<Duration>,
}

/// A fully rendered prompt, handed to reedline.
pub struct KrshPrompt {
	left: String,
	continuation: String,
}

impl KrshPrompt {
	pub fn new(ctx: &PromptContext) -> Self {
		let left = (ctx.style == Some("starship"))
			.then(|| starship(ctx))
			.flatten()
			.unwrap_or_else(|| default_prompt(ctx));
		// Like fish: continuation lines are indented to line up with the first.
		let continuation = " ".repeat(last_line_width(&left));
		Self { left, continuation }
	}

	/// A prompt the shell rendered itself (`$PS1` / `$PS2`).
	pub fn from_parts(left: String, continuation: String) -> Self {
		Self { left, continuation }
	}
}

/// Display width of the line the cursor starts on, ignoring escape sequences.
fn last_line_width(prompt: &str) -> usize {
	let line = prompt.rsplit('\n').next().unwrap_or_default();
	UnicodeWidthStr::width(strip_escapes(line).as_str())
}

/// Drops ANSI escape sequences: CSI (`ESC [ … final`), OSC (`ESC ] … BEL` or
/// `ESC ] … ESC \`, e.g. hyperlinks) and two-byte `ESC x`. Also drops the
/// readline/zsh non-printing markers some prompts wrap them in.
fn strip_escapes(s: &str) -> String {
	let mut out = String::with_capacity(s.len());
	let mut chars = s.chars().peekable();
	while let Some(c) = chars.next() {
		match c {
			'\x1b' => match chars.next() {
				Some('[') => {
					for c in chars.by_ref() {
						if ('\x40'..='\x7e').contains(&c) {
							break;
						}
					}
				}
				Some(']') => {
					while let Some(c) = chars.next() {
						if c == '\x07' {
							break;
						}
						if c == '\x1b' && chars.peek() == Some(&'\\') {
							chars.next();
							break;
						}
					}
				}
				_ => {}
			},
			'\x01' | '\x02' | '\r' => {}
			c => out.push(c),
		}
	}
	out
}

impl reedline::Prompt for KrshPrompt {
	fn render_prompt_left(&self) -> Cow<'_, str> {
		Cow::Borrowed(&self.left)
	}

	fn render_prompt_right(&self) -> Cow<'_, str> {
		Cow::Borrowed("")
	}

	fn render_prompt_indicator(&self, _mode: PromptEditMode) -> Cow<'_, str> {
		Cow::Borrowed("")
	}

	fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
		Cow::Borrowed(&self.continuation)
	}

	fn render_prompt_history_search_indicator(&self, search: PromptHistorySearch) -> Cow<'_, str> {
		let prefix = match search.status {
			PromptHistorySearchStatus::Passing => "",
			PromptHistorySearchStatus::Failing => "failing ",
		};
		Cow::Owned(format!("({prefix}reverse-search: {}) ", search.term))
	}

	// The prompt brings its own colors (starship) or none at all.
	fn get_prompt_color(&self) -> Color {
		Color::Default
	}

	fn get_prompt_multiline_color(&self) -> Color {
		Color::Default
	}

	fn get_indicator_color(&self) -> Color {
		Color::Default
	}
}

fn starship(ctx: &PromptContext) -> Option<String> {
	let mut cmd = Command::new("starship");
	// starship must see the shell's state, not kryshell's own process: `cd` and
	// `export` change the former only (e.g. starship shows `$PWD`, not `--path`).
	cmd.arg("prompt")
		.env_clear()
		.envs(ctx.env.iter().map(|(k, v)| (k, v)))
		.env("PWD", ctx.cwd)
		.current_dir(ctx.cwd)
		.env("STARSHIP_SHELL", "krsh")
		.env("STARSHIP_SESSION_KEY", ctx.session_id)
		.stdin(Stdio::null())
		.stderr(Stdio::null());

	cmd.arg(format!("--status={}", ctx.last_status))
		.arg("--jobs=0")
		.arg(format!("--path={}", ctx.cwd))
		.arg(format!("--logical-path={}", ctx.cwd));
	if let Some(d) = ctx.last_duration {
		cmd.arg(format!("--cmd-duration={}", d.as_millis()));
	}
	// starship's stdout is a pipe, so it can't detect the width itself
	if let Some((terminal_size::Width(w), _)) = terminal_size::terminal_size() {
		cmd.arg(format!("--terminal-width={w}"));
	}

	let output = cmd.output().ok()?; // None if starship isn't installed
	output
		.status
		.success()
		.then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn default_prompt(ctx: &PromptContext) -> String {
	format!(
		"{}@{} {} $ ",
		ctx.username.unwrap_or("?"),
		gethostname::gethostname().to_string_lossy(),
		ctx.cwd,
	)
}

#[cfg(test)]
mod tests {
	use super::last_line_width;

	#[test]
	fn width_ignores_colors_and_earlier_lines() {
		assert_eq!(last_line_width("user@host ~ $ "), 14);
		assert_eq!(last_line_width("\n~/src on main\n\x1b[1;32m❯\x1b[0m "), 2);
		assert_eq!(last_line_width("\x1b]8;;file:///x\x1b\\x\x1b]8;;\x07> "), 3);
	}
}
