use crate::environment::EnvironmentVariableKind;
use crate::prompt::get_prompt;
use std::io::Write;

pub mod builtins;
mod command;
pub mod environment;
pub mod path;
mod prompt;
pub mod shell_error;
pub mod files;

fn main() {
	let mut env = environment::init().unwrap();

	ctrlc::set_handler(|| {}).expect("Error setting Ctrl-C handler");

	loop {
		let args = command::get_input(get_prompt(&env));
		match command::run_command(&mut env, args) {
			Ok(status) => {
				env.set(EnvironmentVariableKind::LastExitStatus, status.to_string());
			}
			Err(error) => {
				eprintln!("{error}");
				env.set(EnvironmentVariableKind::LastExitStatus, "1");
			}
		}
		std::io::stdout().flush().unwrap();
	}
}
