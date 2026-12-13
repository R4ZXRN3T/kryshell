use crate::environment::EnvironmentVariableKind;
use crate::files::history;
use crate::files::history::Format::Jsonl;
use crate::prompt::{PromptContext, get_prompt};
use std::io::Write;
use std::time::Duration;

pub mod builtins;
mod command;
pub mod environment;
pub mod files;
pub mod path;
mod prompt;
pub mod shell_error;

pub fn new_session_id() -> String {
	uuid::Uuid::now_v7().simple().to_string()
}

fn main() {
	let mut env = environment::init().unwrap();

	let sid = new_session_id();

	let original_env = environment::init().unwrap();
	let result = files::config::run_config(&mut env);
	if result.is_err() {
		env = original_env;
	}

	let history = history::History::open(files::paths::default_history_file().unwrap(), Jsonl).unwrap();

	ctrlc::set_handler(|| {}).expect("Error setting Ctrl-C handler");

	let mut last_duration: Option<Duration> = None;

	loop {
		let prompt = get_prompt(&PromptContext {
			env: &env,
			session_id: &sid,
			last_duration,
		});
		let args = command::get_input(prompt);
		let mut history_entry = history::HistoryEntry::new(args.join(" "));
		match command::run_command(&mut env, args) {
			Ok(status) => {
				env.set(EnvironmentVariableKind::LastExitStatus, status.to_string());
			}
			Err(error) => {
				eprintln!("{error}");
				env.set(EnvironmentVariableKind::LastExitStatus, "1");
			}
		}
		history_entry.cwd = env.get(EnvironmentVariableKind::WorkingDirectory).cloned();
		history_entry.exit = Some(
			env.get(EnvironmentVariableKind::LastExitStatus)
				.cloned()
				.unwrap()
				.parse()
				.unwrap(),
		);
		history_entry.dur = Some((history::now_ms() - history_entry.ts) as u64);
		last_duration = history_entry.dur.map(Duration::from_millis);
		history_entry.host = Some(gethostname::gethostname().to_string_lossy().to_string());
		history_entry.sid = Some(sid.clone());
		history.append(&history_entry);
		std::io::stdout().flush().unwrap();
	}
}
