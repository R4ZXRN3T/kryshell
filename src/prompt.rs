use crate::environment::Environment;
use crate::environment::EnvironmentVariableKind::{LastExitStatus, Prompt, Username, WorkingDirectory};
use std::process::{Command, Stdio};
use std::time::Duration;

pub struct PromptContext<'a> {
	pub env: &'a Environment,
	pub session_id: &'a str,
	pub last_duration: Option<Duration>,
}

pub fn get_prompt(ctx: &PromptContext) -> String {
	if ctx.env.get(Prompt).is_some_and(|p| p == "starship") {
		if let Some(prompt) = starship_prompt(ctx) {
			return prompt;
		}
	}
	default_prompt(ctx.env)
}

fn starship_prompt(ctx: &PromptContext) -> Option<String> {
	let status = ctx.env.get(LastExitStatus).map(String::as_str).unwrap_or("0");

	let mut cmd = Command::new("starship");
	cmd.arg("prompt")
		.arg(format!("--status={status}"))
		.arg("--jobs=0") // no job control yet
		.env("STARSHIP_SHELL", "krsh")
		.env("STARSHIP_SESSION_KEY", ctx.session_id)
		.stdin(Stdio::null())
		.stderr(Stdio::null());

	if let Some(cwd) = ctx.env.get(WorkingDirectory) {
		cmd.arg(format!("--path={cwd}"));
	}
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

fn default_prompt(env: &Environment) -> String {
	format!(
		"{}@{} {} $ ",
		env.get(Username).map(String::as_str).unwrap_or("?"),
		gethostname::gethostname().to_string_lossy(),
		env.get(WorkingDirectory).map(String::as_str).unwrap_or("?"),
	)
}
