//! POSIX mode (`krsh --posix`): behave as much like a POSIX `sh` as possible.
//!
//! It is switched on by `--posix`, by `POSIXLY_CORRECT` being set in the
//! environment, or by running kryshell under the name `sh` (like bash does).
//!
//! What changes:
//! - brush runs in its POSIX and `sh` modes: bash-only syntax (`[[ ]]`, arrays,
//!   `<<<`, `&>`, `|&`, …) is a syntax error, special builtins behave as POSIX
//!   says (errors in them are fatal, functions can't shadow them, …);
//! - only the POSIX builtins are available (plus `echo` and `printf`, which every
//!   `sh` has built in and which Windows has no binaries for); `source`, `shopt`,
//!   `declare`, kryshell's `clear` and other extensions are gone;
//! - aliases are expanded in non-interactive shells too;
//! - kryshell's startup files are not read; an interactive shell sources the file
//!   named by `$ENV` instead;
//! - the prompt is `$PS1` / `$PS2` (default `$ ` / `> `) instead of kryshell's own
//!   or starship's, and `$PROMPT_COMMAND` is not run;
//! - `POSIXLY_CORRECT` is set, so the shell can tell it's in POSIX mode.
//!
//! The interactive niceties (highlighting, suggestions, completion) stay: they
//! don't change what a command means.
//!
//! On Windows full compliance is out of reach (no `fork`, no Unix signals or
//! permissions, no `kill`/`umask`/`ulimit` builtins, `\` paths, …), but the
//! language itself behaves the same.

use brush_core::{Shell, ShellExtensions, ShellVariable};
use std::path::Path;

/// The variable that asks GNU tools (and bash, and kryshell) for POSIX behavior.
pub const POSIXLY_CORRECT: &str = "POSIXLY_CORRECT";

/// Whether POSIX mode is wanted even without `--posix`: `POSIXLY_CORRECT` is
/// set, or the shell was started as `sh`.
pub fn implied(argv0: Option<&str>) -> bool {
	std::env::var_os(POSIXLY_CORRECT).is_some() || argv0.is_some_and(invoked_as_sh)
}

/// Whether `argv0` names `sh` (`sh`, `/bin/sh`, `-sh` for login shells, `sh.exe`).
fn invoked_as_sh(argv0: &str) -> bool {
	let name = argv0.rsplit(['/', '\\']).next().unwrap_or(argv0);
	let name = name.strip_prefix('-').unwrap_or(name);
	let name = name
		.strip_suffix(".exe")
		.or_else(|| name.strip_suffix(".EXE"))
		.unwrap_or(name);
	name == "sh"
}

/// Whether `shell` was started in POSIX mode (`set -o posix` alone doesn't count:
/// it changes brush's behavior, but not kryshell's).
pub fn enabled<SE: ShellExtensions>(shell: &Shell<SE>) -> bool {
	shell.options().sh_mode
}

/// Finishes setting up a shell built in POSIX mode.
pub fn install<SE: ShellExtensions>(shell: &mut Shell<SE>) {
	// echo and printf are regular utilities, but every sh has them built in, and
	// brush's `sh` builtin set leaves them to binaries that Windows doesn't have.
	let bash = brush_builtins::default_builtins::<SE>(brush_builtins::BuiltinSet::BashMode);
	for name in ["echo", "printf"] {
		if let Some(registration) = bash.get(name) {
			shell.builtins_mut().register(name, registration.clone());
		}
	}

	// POSIX expands aliases in every shell, not only interactive ones.
	shell.options_mut().expand_aliases = true;

	if shell.env_str(POSIXLY_CORRECT).is_none() {
		let _ = shell.set_env_global(POSIXLY_CORRECT, ShellVariable::new("y"));
	}
}

/// Sources `$ENV` (after parameter expansion), as POSIX says an interactive shell does.
pub async fn source_env_file<SE: ShellExtensions>(shell: &mut Shell<SE>) {
	let Some(spec) = shell.env_str("ENV").map(|s| s.into_owned()).filter(|s| !s.is_empty()) else {
		return;
	};
	let params = shell.default_exec_params();
	let path = match shell.basic_expand_string(&params, &spec).await {
		Ok(path) if !path.is_empty() => path,
		Ok(_) => return,
		Err(err) => {
			let _ = shell.display_error(&mut shell.stderr(), &err);
			return;
		}
	};
	if let Err(err) = crate::source::source_file(shell, Path::new(&path), &[], &params).await {
		let _ = shell.display_error(&mut shell.stderr(), &err);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn recognizes_sh() {
		assert!(invoked_as_sh("sh"));
		assert!(invoked_as_sh("/bin/sh"));
		assert!(invoked_as_sh("-sh"));
		assert!(invoked_as_sh(r"C:\tools\sh.exe"));
		assert!(!invoked_as_sh("krsh"));
		assert!(!invoked_as_sh("bash"));
		assert!(!invoked_as_sh("/usr/bin/zsh"));
	}
}
