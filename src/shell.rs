//! kryshell's flavor of the brush shell.

use brush_core::extensions::{ErrorFormatter, ShellExtensions, ShellExtensionsImpl};

/// The shell type used throughout kryshell.
pub type Shell = brush_core::Shell<Extensions>;

/// brush defaults, except for how errors are printed.
pub type Extensions = ShellExtensionsImpl<KrshErrorFormatter>;

/// Prefixes shell errors with `kryshell:` instead of brush's `error:`.
#[derive(Clone, Default)]
pub struct KrshErrorFormatter;

impl ErrorFormatter for KrshErrorFormatter {
	fn format_error(&self, error: &brush_core::Error, _shell: &brush_core::Shell<impl ShellExtensions>) -> String {
		format!("kryshell: {error:#}\n")
	}
}
