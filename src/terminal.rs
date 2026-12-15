//! Shell integration: tells the terminal what the shell is doing.
//!
//! * **OSC 133** marks prompts, typed commands and their output (reedline marks
//!   the prompt, the REPL the command start and end). Terminals use this to tell
//!   whether a command is running, e.g. kitty only asks for confirmation when
//!   closing a window if one is, and can jump between prompts.
//! * **OSC 7** reports the working directory, so new windows / tabs open there.
//! * **OSC 2** sets the window title: the working directory at the prompt, the
//!   command while it runs.
//!
//! Set `KRYSHELL_SHELL_INTEGRATION=0` (or `off`) to turn it off; read at startup.

use std::io::{IsTerminal, Write};

pub const VAR: &str = "KRYSHELL_SHELL_INTEGRATION";

/// Longest command shown in the title, in characters.
const MAX_TITLE: usize = 80;

pub struct Integration {
	enabled: bool,
	host: String,
}

impl Integration {
	/// `setting` is the value of [`VAR`], if set.
	pub fn new(setting: Option<&str>, host: &str) -> Self {
		let off =
			setting.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"));
		let dumb = std::env::var("TERM").is_ok_and(|t| t == "dumb");
		Self {
			enabled: !off && !dumb && std::io::stdout().is_terminal(),
			host: host.to_owned(),
		}
	}

	pub fn enabled(&self) -> bool {
		self.enabled
	}

	/// Before the prompt: reports the working directory and shows it in the title.
	pub fn prompt(&self, cwd: &str, home: Option<&str>) {
		if self.enabled {
			self.write(&format!("{}{}", cwd_report(&self.host, cwd), title(&tilde(cwd, home))));
		}
	}

	/// A command line was accepted and is about to run.
	pub fn command_start(&self, line: &str) {
		if self.enabled {
			self.write(&format!("{}\x1b]133;C\x1b\\", title(&command_title(line))));
		}
	}

	/// The command line finished with `status`.
	pub fn command_end(&self, status: u8) {
		if self.enabled {
			self.write(&format!("\x1b]133;D;{status}\x1b\\"));
		}
	}

	fn write(&self, s: &str) {
		let mut stdout = std::io::stdout();
		let _ = stdout.write_all(s.as_bytes());
		let _ = stdout.flush();
	}
}

/// OSC 7 with a `file://` URL.
fn cwd_report(host: &str, cwd: &str) -> String {
	let path = if cfg!(windows) {
		format!("/{}", cwd.replace('\\', "/"))
	} else {
		cwd.to_owned()
	};
	format!("\x1b]7;file://{}{}\x1b\\", percent_encode(host), percent_encode(&path))
}

/// OSC 2, with control characters (which would end the sequence early) dropped.
fn title(text: &str) -> String {
	let text: String = text.chars().filter(|c| !c.is_control()).collect();
	format!("\x1b]2;{text}\x1b\\")
}

/// The first line of the command, shortened.
fn command_title(line: &str) -> String {
	let first = line.trim().lines().next().unwrap_or_default();
	let more = line.trim().lines().nth(1).is_some();
	let mut title: String = first.chars().take(MAX_TITLE).collect();
	if more || first.chars().nth(MAX_TITLE).is_some() {
		title.push('…');
	}
	title
}

fn tilde(cwd: &str, home: Option<&str>) -> String {
	match home.filter(|h| !h.is_empty()).and_then(|h| cwd.strip_prefix(h)) {
		Some("") => "~".to_owned(),
		Some(rest) if rest.starts_with('/') => format!("~{rest}"),
		_ => cwd.to_owned(),
	}
}

fn percent_encode(s: &str) -> String {
	let mut out = String::with_capacity(s.len());
	for b in s.bytes() {
		if b.is_ascii_alphanumeric() || b"/-._~:".contains(&b) {
			out.push(b as char);
		} else {
			out.push_str(&format!("%{b:02X}"));
		}
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn reports_cwd_as_url() {
		if cfg!(windows) {
			return;
		}
		assert_eq!(
			cwd_report("box", "/home/me/My Dir"),
			"\x1b]7;file://box/home/me/My%20Dir\x1b\\"
		);
	}

	#[test]
	fn titles() {
		assert_eq!(tilde("/home/me", Some("/home/me")), "~");
		assert_eq!(tilde("/home/me/src", Some("/home/me")), "~/src");
		assert_eq!(tilde("/home/meow", Some("/home/me")), "/home/meow");
		assert_eq!(command_title("  ls -la \n"), "ls -la");
		assert_eq!(command_title("for i in 1\ndo echo; done"), "for i in 1…");
		assert_eq!(title("a\x07b"), "\x1b]2;ab\x1b\\");
	}
}
