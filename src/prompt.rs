use reedline::{Color, PromptEditMode, PromptHistorySearch, PromptHistorySearchStatus};
use std::borrow::Cow;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

/// Everything the prompt needs, snapshotted from the shell before each read.
pub struct PromptContext<'a> {
	/// `KRYSHELL_PROMPT` (e.g. `starship`).
	pub style: Option<&'a str>,
	pub username: Option<&'a str>,
	pub cwd: &'a str,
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
		if ctx.style == Some("starship")
			&& let Some(left) = starship(ctx, false)
		{
			// The continuation prompt doesn't depend on shell state, so starship is
			// asked only once per session instead of on every prompt.
			static CONTINUATION: OnceLock<String> = OnceLock::new();
			let continuation = CONTINUATION
				.get_or_init(|| starship(ctx, true).unwrap_or_else(|| "> ".to_owned()))
				.clone();
			return Self { left, continuation };
		}
		Self {
			left: default_prompt(ctx),
			continuation: "> ".to_owned(),
		}
	}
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

fn starship(ctx: &PromptContext, continuation: bool) -> Option<String> {
	let mut cmd = Command::new("starship");
	cmd.arg("prompt")
		.env("STARSHIP_SHELL", "krsh")
		.env("STARSHIP_SESSION_KEY", ctx.session_id)
		.stdin(Stdio::null())
		.stderr(Stdio::null());

	if continuation {
		cmd.arg("--continuation");
	} else {
		cmd.arg(format!("--status={}", ctx.last_status))
			.arg("--jobs=0")
			.arg(format!("--path={}", ctx.cwd));
		if let Some(d) = ctx.last_duration {
			cmd.arg(format!("--cmd-duration={}", d.as_millis()));
		}
		// starship's stdout is a pipe, so it can't detect the width itself
		if let Some((terminal_size::Width(w), _)) = terminal_size::terminal_size() {
			cmd.arg(format!("--terminal-width={w}"));
		}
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
