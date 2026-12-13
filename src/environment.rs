use std::collections::HashMap;
use std::env;
use std::env::VarError;

#[cfg(windows)]
const USER_VARIABLE: &str = "USERNAME";

#[cfg(not(windows))]
const USER_VARIABLE: &str = "USER";

#[cfg(windows)]
const HOME_VARIABLE: &str = "USERPROFILE";

#[cfg(not(windows))]
const HOME_VARIABLE: &str = "HOME";

pub struct Environment {
	vars: HashMap<EnvironmentVariableKind, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EnvironmentVariableKind {
	Username,
	HomeDirectory,
	Path,
	WorkingDirectory,
	LastExitStatus,
	Prompt,
}

impl Environment {
	pub fn new() -> Self {
		Self { vars: HashMap::new() }
	}

	pub fn add(&mut self, kind: EnvironmentVariableKind, value: impl Into<String>) {
		self.vars.insert(kind, value.into());
	}

	pub fn get(&self, kind: EnvironmentVariableKind) -> Option<&String> {
		self.vars.get(&kind)
	}

	pub fn set(&mut self, kind: EnvironmentVariableKind, value: impl Into<String>) {
		self.vars.insert(kind, value.into());
		match kind {
			EnvironmentVariableKind::Username => unsafe {
				env::set_var(
					USER_VARIABLE,
					self.get(EnvironmentVariableKind::Username).unwrap_or(&"".to_string()),
				);
			},
			EnvironmentVariableKind::HomeDirectory => {}
			EnvironmentVariableKind::Path => {}
			EnvironmentVariableKind::WorkingDirectory => {}
			EnvironmentVariableKind::LastExitStatus => {}
			EnvironmentVariableKind::Prompt => {}
		}
	}

	pub fn remove(&mut self, kind: EnvironmentVariableKind) -> Option<String> {
		self.vars.remove(&kind)
	}

	pub fn clear(&mut self) {
		self.vars.clear();
	}

	pub fn refresh(&mut self) -> Result<(), EnvironmentError> {
		self.clear();
		self.add(EnvironmentVariableKind::Username, env::var(USER_VARIABLE)?);
		self.add(EnvironmentVariableKind::HomeDirectory, env::var(HOME_VARIABLE)?);
		self.add(EnvironmentVariableKind::Path, env::var("PATH")?);
		self.add(
			EnvironmentVariableKind::WorkingDirectory,
			env::current_dir()?.to_string_lossy().to_string(),
		);
		if let Ok(prompt) = env::var("KRYSHELL_PROMPT") {
			self.add(EnvironmentVariableKind::Prompt, prompt);
		}
		Ok(())
	}
}

#[derive(Debug)]
pub enum EnvironmentError {
	NotSetError,
	NotUnicodeError,
}

impl From<VarError> for EnvironmentError {
	fn from(value: VarError) -> Self {
		match value {
			VarError::NotPresent => EnvironmentError::NotSetError,
			VarError::NotUnicode(_) => EnvironmentError::NotUnicodeError,
		}
	}
}
impl From<std::io::Error> for EnvironmentError {
	fn from(value: std::io::Error) -> Self {
		match value {
			_ => EnvironmentError::NotSetError,
		}
	}
}

pub fn init() -> Result<Environment, EnvironmentError> {
	let mut env = Environment::new();
	env.refresh()?;
	Ok(env)
}
