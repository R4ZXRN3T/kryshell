use crate::builtins;
use crate::environment::Environment;
use crate::shell_error::ShellError;
use std::io::Write;
use std::process::Command;
use std::process::Stdio;

pub fn get_input(prompt: String) -> Vec<String> {
	print!("{}", prompt);
	std::io::stdout().flush().unwrap();
	let mut input = String::new();
	match std::io::stdin().read_line(&mut input) {
		Ok(_) => {}
		Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
			println!();
			return Vec::new();
		}
		Err(error) => panic!("Could not read input: {error}"),
	}

	input = input.replace("\n", "");

	let args = input.split_whitespace().collect::<Vec<_>>();
	args.iter().map(|s| s.to_string()).collect::<Vec<String>>()
}

pub fn run_command(env: &mut Environment, args: Vec<String>) -> Result<i32, ShellError> {
	if args.is_empty() {
		return Ok(0);
	}

	match args[0].as_str() {
		"cd" => {
			builtins::cd::cd(env, &args).map_err(ShellError::from)?;
			Ok(0)
		}
		"exit" => builtins::exit::exit(args),
		_ => run_external_command(&args),
	}
}

pub fn run_external_command(args: &[String]) -> Result<i32, ShellError> {
	if args.is_empty() {
		return Ok(0);
	}

	let command = &args[0];

	let mut child = Command::new(command)
		.args(&args[1..])
		.stdin(Stdio::inherit())
		.stdout(Stdio::inherit())
		.stderr(Stdio::inherit())
		.spawn()
		.map_err(|source| {
			if source.kind() == std::io::ErrorKind::NotFound {
				ShellError::CommandNotFound {
					command: command.clone(),
				}
			} else {
				ShellError::Spawn {
					command: command.clone(),
					source,
				}
			}
		})?;

	let status = child.wait().map_err(|source| ShellError::Wait {
		command: command.clone(),
		source,
	})?;

	Ok(status.code().unwrap_or(1))
}
