use crate::environment::Environment;
use crate::environment::EnvironmentVariableKind::WorkingDirectory;
use std::fmt;
use std::io;
use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub enum CdError {
	IllegalArguments,
	DirectoryNotFound(PathBuf),
	NotADirectory(PathBuf),
	PermissionDenied(PathBuf),
	Io { path: PathBuf, source: io::ErrorKind },
	CurrentDirectory(io::ErrorKind),
}

impl fmt::Display for CdError {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::IllegalArguments => write!(formatter, "usage: cd <directory>"),
			Self::DirectoryNotFound(path) => {
				write!(formatter, "directory not found: {}", path.display())
			}
			Self::NotADirectory(path) => {
				write!(formatter, "{} is not a directory", path.display())
			}
			Self::PermissionDenied(path) => {
				write!(formatter, "permission denied: {}", path.display())
			}
			Self::Io { path, source } => {
				write!(formatter, "cannot change directory to {}: {source}", path.display())
			}
			Self::CurrentDirectory(source) => {
				write!(formatter, "changed directory, but could not determine it: {source}")
			}
		}
	}
}

pub fn cd(env: &mut Environment, args: &Vec<String>) -> Result<(), CdError> {
	if args.len() != 2 {
		return Err(CdError::IllegalArguments);
	}

	let path = PathBuf::from(&args[1]);
	std::env::set_current_dir(&path).map_err(|error| match error.kind() {
		io::ErrorKind::NotFound => CdError::DirectoryNotFound(path.clone()),
		io::ErrorKind::NotADirectory => CdError::NotADirectory(path.clone()),
		io::ErrorKind::PermissionDenied => CdError::PermissionDenied(path.clone()),
		source => CdError::Io {
			path: path.clone(),
			source,
		},
	})?;

	let current_directory = std::env::current_dir().map_err(|error| CdError::CurrentDirectory(error.kind()))?;
	env.set(WorkingDirectory, current_directory.to_string_lossy());
	Ok(())
}
