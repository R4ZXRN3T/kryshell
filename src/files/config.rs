//! Sourcing the startup files (see [`crate::files::paths::startup_files`]).

use brush_core::{Shell, ShellExtensions, SourceInfo};
use std::io::Write;
use std::path::Path;

/// Sources every existing startup file in order. Errors are reported and skipped,
/// so a broken config never prevents the shell from starting.
pub async fn source_startup_files<SE: ShellExtensions>(shell: &mut Shell<SE>, interactive: bool) {
	for file in crate::files::paths::startup_files(interactive) {
		if let Err(message) = source_file(shell, &file).await {
			let mut stderr = shell.stderr();
			let _ = write!(stderr, "kryshell: {}: {message}", file.display());
		}
	}
}

/// Sources one file like bash's `source`, except that Windows (CRLF) line endings
/// are accepted. Bash would treat each `\r` as part of the last word, turning a
/// blank line into a command named `\r` and `export X=y` into `X=$'y\r'`.
async fn source_file<SE: ShellExtensions>(shell: &mut Shell<SE>, file: &Path) -> Result<(), String> {
	let bytes = std::fs::read(file).map_err(|err| format!("{err}\n"))?;
	let text = normalize_line_endings(&String::from_utf8_lossy(&bytes));
	let program = shell.parse_string(text).map_err(|err| format!("{err}\n"))?;

	let params = shell.default_exec_params();
	let source_info = SourceInfo::from(file.to_path_buf());
	if let Err(err) = shell
		.source_program(&program, &source_info, std::iter::empty::<String>(), &params)
		.await
	{
		let mut message = Vec::new();
		let _ = shell.display_error(&mut message, &err);
		return Err(String::from_utf8_lossy(&message).into_owned());
	}
	Ok(())
}

/// Turns `\r\n` into `\n`; a lone `\r` is left alone.
pub fn normalize_line_endings(text: &str) -> String {
	text.replace("\r\n", "\n")
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn crlf_config_is_sourced_like_lf() {
		let dir = std::env::temp_dir().join(format!("krsh-config-{}", std::process::id()));
		std::fs::create_dir_all(&dir).unwrap();
		let file = dir.join("config.krsh");
		std::fs::write(
			&file,
			"export KRYSHELL_PROMPT=starship\r\n   \r\n\r\nalias cls=\"clear\"\r\n",
		)
		.unwrap();

		use brush_builtins::ShellBuilderExt as _;
		let mut shell = Shell::builder()
			.default_builtins(brush_builtins::BuiltinSet::BashMode)
			.build()
			.await
			.unwrap();
		source_file(&mut shell, &file).await.unwrap();

		assert_eq!(shell.env_str("KRYSHELL_PROMPT").as_deref(), Some("starship"));
		assert_eq!(shell.last_exit_status(), 0);
		std::fs::remove_dir_all(&dir).unwrap();
	}

	#[test]
	fn only_crlf_pairs_are_changed() {
		assert_eq!(normalize_line_endings("a\r\nb\rc\n"), "a\nb\rc\n");
	}
}
