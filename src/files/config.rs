//! Sourcing the startup files (see [`crate::files::paths::startup_files`]).

use brush_core::{Shell, ShellExtensions};
use std::io::Write;

/// Sources every existing startup file in order. Errors are reported and skipped,
/// so a broken config never prevents the shell from starting.
pub async fn source_startup_files<SE: ShellExtensions>(shell: &mut Shell<SE>, interactive: bool) {
	for file in crate::files::paths::startup_files(interactive) {
		let params = shell.default_exec_params();
		if let Err(err) = shell.source_script(&file, std::iter::empty::<String>(), &params).await {
			let mut stderr = shell.stderr();
			let _ = write!(stderr, "kryshell: {}: ", file.display());
			let _ = shell.display_error(&mut stderr, &err);
		}
	}
}
