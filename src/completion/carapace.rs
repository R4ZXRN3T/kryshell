//! Argument completion through [carapace](https://carapace.sh), if it's on
//! `PATH`: completions with descriptions for 1000+ commands (git branches,
//! cargo targets, npm scripts, package names, …).
//!
//! `carapace <cmd> export <cmd> <args…> <current word>` prints JSON; see
//! [`Export`].

use nu_ansi_term::{Color, Style};
use serde::Deserialize;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long a completion may take before it's given up on.
const TIMEOUT: Duration = Duration::from_secs(3);

pub struct Carapace {
	exe: PathBuf,
	/// The commands carapace has completers for.
	commands: HashSet<String>,
}

#[derive(Deserialize)]
pub struct Export {
	/// Suffixes after which no space is appended; `*` for all.
	#[serde(default)]
	pub nospace: String,
	#[serde(default)]
	pub values: Vec<Value>,
}

#[derive(Deserialize)]
pub struct Value {
	pub value: String,
	#[serde(default)]
	pub display: String,
	#[serde(default)]
	pub description: String,
	#[serde(default)]
	pub style: String,
}

impl Export {
	/// Whether a space should follow `value` once inserted.
	pub fn wants_space(&self, value: &str) -> bool {
		!(self.nospace == "*" || value.chars().next_back().is_some_and(|c| self.nospace.contains(c)))
	}
}

impl Carapace {
	/// Asks the carapace at `exe` which commands it completes. Slow-ish (tens of
	/// milliseconds), so it's done while scanning `PATH`.
	pub fn new(exe: PathBuf) -> Option<Self> {
		let output = run(Command::new(&exe).arg("--list"))?;
		// `{"git": [{…}], …}`; older versions print one name per line.
		let commands = match serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(&output) {
			Ok(map) => map.into_iter().map(|(name, _)| name).collect(),
			Err(_) => String::from_utf8_lossy(&output)
				.lines()
				.filter_map(|l| l.split_whitespace().next())
				.map(str::to_owned)
				.collect(),
		};
		Some(Self { exe, commands })
	}

	pub fn supports(&self, command: &str) -> bool {
		self.commands.contains(command)
	}

	/// Completes the last of `words` (the command name first).
	pub fn complete(&self, words: &[String], cwd: &Path, env: &[(String, String)]) -> Option<Export> {
		let command = words.first()?;
		let output = run(Command::new(&self.exe)
			.arg(command)
			.arg("export")
			.args(words)
			.current_dir(cwd)
			.envs(env.iter().map(|(k, v)| (k, v))))?;
		serde_json::from_slice(&output).ok()
	}
}

/// Runs `command` and returns its output, unless it fails or takes too long.
fn run(command: &mut Command) -> Option<Vec<u8>> {
	let mut child = command
		.stdin(Stdio::null())
		.stdout(Stdio::piped())
		.stderr(Stdio::null())
		.spawn()
		.ok()?;
	let mut stdout = child.stdout.take()?;
	// Read concurrently: a full pipe would block the child otherwise.
	let reader = std::thread::spawn(move || {
		let mut out = Vec::new();
		stdout.read_to_end(&mut out).map(|_| out)
	});
	let deadline = Instant::now() + TIMEOUT;
	let status = loop {
		match child.try_wait() {
			Ok(Some(status)) => break status,
			Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(2)),
			_ => {
				let _ = child.kill();
				let _ = child.wait();
				return None;
			}
		}
	};
	let out = reader.join().ok()?.ok()?;
	status.success().then_some(out)
}

/// Turns a carapace style (`"bold blue"`, `"dim bright-green"`, …) into a terminal style.
pub fn style(spec: &str) -> Style {
	let mut style = Style::new();
	for part in spec.split_whitespace() {
		let (bright, name) = match part.strip_prefix("bright-") {
			Some(name) => (true, name),
			None => (false, part),
		};
		let color = match name {
			"black" => Some(if bright { Color::DarkGray } else { Color::Black }),
			"red" => Some(if bright { Color::LightRed } else { Color::Red }),
			"green" => Some(if bright { Color::LightGreen } else { Color::Green }),
			"yellow" => Some(if bright { Color::LightYellow } else { Color::Yellow }),
			"blue" => Some(if bright { Color::LightBlue } else { Color::Blue }),
			"magenta" => Some(if bright { Color::LightPurple } else { Color::Purple }),
			"cyan" => Some(if bright { Color::LightCyan } else { Color::Cyan }),
			"white" => Some(if bright { Color::White } else { Color::LightGray }),
			_ => None,
		};
		match (color, name) {
			(Some(color), _) => style = style.fg(color),
			(None, "bold") => style = style.bold(),
			(None, "dim") => style = style.dimmed(),
			(None, "italic") => style = style.italic(),
			(None, "underlined") => style = style.underline(),
			_ => {}
		}
	}
	style
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parses_export() {
		let json = r#"{"version":"v1.18.2","messages":[],"noprefix":"","nospace":".","usage":"","values":[{"value":"--release","display":"--release","description":"Build in release mode","tag":"longhand flags"}]}"#;
		let export: Export = serde_json::from_str(json).unwrap();
		assert_eq!(export.values.len(), 1);
		assert_eq!(export.values[0].description, "Build in release mode");
		assert!(export.wants_space("--release"));
		assert!(!export.wants_space("--target."));
	}

	#[test]
	fn styles() {
		assert_eq!(style("dim green"), Style::new().fg(Color::Green).dimmed());
		assert_eq!(style("bold bright-blue"), Style::new().fg(Color::LightBlue).bold());
		assert_eq!(style(""), Style::new());
	}
}
