use crate::builtins::cd::CdError;
use std::fmt;

#[derive(Debug)]
pub enum ShellError {
	CommandNotFound { command: String },
	Spawn { command: String, source: std::io::Error },
	Wait { command: String, source: std::io::Error },
	Builtin { command: &'static str, source: CdError },
}

impl fmt::Display for ShellError {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::CommandNotFound { command } => {
				write!(formatter, "kryshell: {command}: command not found")
			}
			Self::Spawn { command, source } => {
				write!(formatter, "kryshell: {command}: {source}")
			}
			Self::Wait { command, source } => {
				write!(formatter, "kryshell: {command}: {source}")
			}
			Self::Builtin { command, source } => write!(formatter, "kryshell: {command}: {source}"),
		}
	}
}

impl From<CdError> for ShellError {
	fn from(source: CdError) -> Self {
		Self::Builtin { command: "cd", source }
	}
}

impl From<std::io::Error> for ShellError {
	fn from(source: std::io::Error) -> Self {
		Self::Spawn {
			command: String::from("unknown"),
			source,
		}
	}
}
