use crate::environment::Environment;
use crate::shell_error::ShellError;
use etcetera::{BaseStrategy, choose_base_strategy};
use std::path::PathBuf;

pub fn run_config(env: &mut Environment) -> Result<i32, ShellError> {
	let config_file = crate::files::file_utils::read_file_or_create(
		&PathBuf::from(config_dir().to_string_lossy().to_string() + "/config.krsh"),
		"[\x1B[0;33mWARNING\x1B[0m] Config file not found. Creating...",
	)?;
	let lines: Vec<&str> = config_file.split("\n").collect();
	for line in lines {
		crate::command::run_command(env, line.split(" ").map(|s| s.to_owned()).collect())?;
	}
	Ok(0)
}

const APP_DIR: &str = "kryshell";

fn config_dir() -> PathBuf {
	if let Some(p) = std::env::var_os("KRYSHELL_CONFIG") {
		return PathBuf::from(p);
	}
	if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
		return PathBuf::from(xdg).join(APP_DIR);
	}
	choose_base_strategy().expect("no home dir").config_dir().join(APP_DIR)
}
