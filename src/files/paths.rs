//! Where kryshell keeps its files.
//!
//! | kind    | Linux / macOS                  | Windows                    |
//! |---------|--------------------------------|----------------------------|
//! | config  | ~/.config/kryshell             | %APPDATA%\kryshell         |
//! | data    | ~/.local/share/kryshell        | %APPDATA%\kryshell\data    |
//! | state   | ~/.local/state/kryshell        | %LOCALAPPDATA%\kryshell    |
//!
//! `XDG_*_HOME` is honored on every platform, `KRYSHELL_CONFIG` and
//! `KRYSHELL_HISTFILE` override everything.

use etcetera::{BaseStrategy, choose_base_strategy};
use std::{
	env, fs, io,
	path::{Path, PathBuf},
};

pub const APP_DIR: &str = "kryshell";

/// Read an env var as a path, treating unset *and* empty as "not set" (XDG spec).
fn env_path(var: &str) -> Option<PathBuf> {
	env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from)
}

// ---------------------------------------------------------------------------
// Directories
// ---------------------------------------------------------------------------

/// Config directory. `KRYSHELL_CONFIG` points at the directory itself.
pub fn config_dir() -> Option<PathBuf> {
	if let Some(p) = env_path("KRYSHELL_CONFIG") {
		return Some(p);
	}
	if let Some(p) = env_path("XDG_CONFIG_HOME") {
		return Some(p.join(APP_DIR));
	}
	Some(choose_base_strategy().ok()?.config_dir().join(APP_DIR))
}

/// Persistent data: plugins, generated completions, …
#[expect(dead_code, reason = "nothing stores data files yet")]
pub fn data_dir() -> Option<PathBuf> {
	if let Some(p) = env_path("XDG_DATA_HOME") {
		return Some(p.join(APP_DIR));
	}
	let dir = choose_base_strategy().ok()?.data_dir().join(APP_DIR);
	// On Windows config and data share %APPDATA%\kryshell, so keep data in a subfolder.
	Some(if cfg!(windows) { dir.join("data") } else { dir })
}

/// Machine-local state: history, last directory, … (not roamed on Windows).
pub fn state_dir() -> Option<PathBuf> {
	if let Some(p) = env_path("XDG_STATE_HOME") {
		return Some(p.join(APP_DIR));
	}
	if cfg!(windows) {
		let local =
			env_path("LOCALAPPDATA").or_else(|| etcetera::home_dir().ok().map(|h| h.join("AppData").join("Local")))?;
		return Some(local.join(APP_DIR));
	}
	choose_base_strategy().ok()?.state_dir().map(|p| p.join(APP_DIR))
}

// ---------------------------------------------------------------------------
// Config files
// ---------------------------------------------------------------------------

/// `env.krsh` – sourced by every session, interactive or not.
pub fn env_file() -> Option<PathBuf> {
	config_dir().map(|d| d.join("env.krsh"))
}

/// `config.krsh` – sourced by interactive sessions, last.
pub fn config_file() -> Option<PathBuf> {
	config_dir().map(|d| d.join("config.krsh"))
}

/// `conf.d/` – drop-in snippets for interactive sessions.
pub fn conf_d_dir() -> Option<PathBuf> {
	config_dir().map(|d| d.join("conf.d"))
}

/// Classic `~/.krshrc`, for people who like bash-style rc files.
pub fn legacy_rc_file() -> Option<PathBuf> {
	etcetera::home_dir().ok().map(|h| h.join(".krshrc"))
}

/// `*.krsh` files in `conf.d/`, sorted by file name.
pub fn conf_d_files() -> Vec<PathBuf> {
	let Some(dir) = conf_d_dir() else { return Vec::new() };
	let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
	let mut files: Vec<PathBuf> = rd
		.filter_map(Result::ok)
		.map(|e| e.path())
		.filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "krsh"))
		.collect();
	files.sort();
	files
}

/// Startup files that exist, in the order they should be sourced.
///
/// non-interactive: env.krsh
/// interactive:     env.krsh → conf.d/*.krsh → config.krsh → ~/.krshrc
pub fn startup_files(interactive: bool) -> Vec<PathBuf> {
	let mut files: Vec<PathBuf> = env_file().into_iter().collect();
	if interactive {
		files.extend(conf_d_files());
		files.extend(config_file());
		files.extend(legacy_rc_file());
	}
	files.retain(|p| p.is_file());
	files
}

// ---------------------------------------------------------------------------
// History
// ---------------------------------------------------------------------------

/// Default value for `$HISTFILE` before the user's config runs.
pub fn default_history_file() -> Option<PathBuf> {
	env_path("KRYSHELL_HISTFILE").or_else(|| state_dir().map(|d| d.join("history.jsonl")))
}

/// Create the parent dir on first write; private on Unix since history can hold secrets.
pub fn ensure_parent_dir(file: &Path) -> io::Result<()> {
	let Some(dir) = file.parent().filter(|d| !d.as_os_str().is_empty()) else {
		return Ok(());
	};
	if dir.is_dir() {
		return Ok(()); // don't touch permissions of dirs the user made themselves
	}
	fs::create_dir_all(dir)?;
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
	}
	Ok(())
}
