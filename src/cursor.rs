//! Cursor shape: one while editing the command line, another while a command runs.
//!
//! | Variable                 | Default        | Used                          |
//! |--------------------------|----------------|-------------------------------|
//! | `KRYSHELL_CURSOR_EDIT`   | `blinking-bar` | while the prompt reads a line |
//! | `KRYSHELL_CURSOR_RUN`    | `default`      | while a command runs          |
//!
//! The defaults match kitty's shell integration for fish: a blinking bar at the
//! prompt, and the terminal's own configured shape (`\e[0 q`) for commands.
//!
//! Values: `block`, `underline`, `bar`, each optionally prefixed with `blinking-`
//! (`blinking-bar`); `default` for the terminal's own configured shape; `none`
//! (or an empty value) to leave the cursor alone.

use std::io::{IsTerminal, Write};

pub const EDIT_VAR: &str = "KRYSHELL_CURSOR_EDIT";
pub const RUN_VAR: &str = "KRYSHELL_CURSOR_RUN";

/// A DECSCUSR cursor shape (`CSI n SP q`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape(u8);

impl Shape {
	/// The terminal's configured default shape.
	pub const DEFAULT: Shape = Shape(0);
	pub const BLINKING_BAR: Shape = Shape(5);

	/// Parses a config value. `Ok(None)` means "don't touch the cursor".
	pub fn parse(value: &str) -> Result<Option<Shape>, ()> {
		let value = value.trim().to_ascii_lowercase();
		let (blinking, base) = match value.strip_prefix("blinking-") {
			Some(base) => (true, base),
			None => (false, value.as_str()),
		};
		let steady = match base {
			"" | "none" if !blinking => return Ok(None),
			"default" if !blinking => return Ok(Some(Shape::DEFAULT)),
			"block" => 2,
			"underline" | "underscore" => 4,
			"bar" | "beam" | "line" => 6,
			_ => return Err(()),
		};
		Ok(Some(Shape(if blinking { steady - 1 } else { steady })))
	}

	fn escape(self) -> String {
		format!("\x1b[{} q", self.0)
	}
}

/// Reads a shape from `value` (the variable's content, `None` if unset),
/// falling back to `default` when unset or invalid.
pub fn configured(value: Option<&str>, default: Shape) -> Option<Shape> {
	match value {
		None => Some(default),
		Some(value) => Shape::parse(value).unwrap_or(Some(default)),
	}
}

/// Sets the cursor shape on stdout, if it is a terminal. Remembers whether it ever
/// changed the shape, so it can hand the terminal back in its default state.
#[derive(Default)]
pub struct Cursor {
	changed: bool,
}

impl Cursor {
	pub fn set(&mut self, shape: Option<Shape>) {
		let Some(shape) = shape else { return };
		let mut stdout = std::io::stdout();
		if !stdout.is_terminal() {
			return;
		}
		let _ = stdout.write_all(shape.escape().as_bytes());
		let _ = stdout.flush();
		self.changed = true;
	}
}

impl Drop for Cursor {
	fn drop(&mut self) {
		if self.changed {
			self.set(Some(Shape::DEFAULT));
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parses_shapes() {
		assert_eq!(Shape::parse("bar"), Ok(Some(Shape(6))));
		assert_eq!(Shape::parse("Blinking-Bar"), Ok(Some(Shape(5))));
		assert_eq!(Shape::parse("block"), Ok(Some(Shape(2))));
		assert_eq!(Shape::parse("blinking-block"), Ok(Some(Shape(1))));
		assert_eq!(Shape::parse("underline"), Ok(Some(Shape(4))));
		assert_eq!(Shape::parse("default"), Ok(Some(Shape(0))));
		assert_eq!(Shape::parse("none"), Ok(None));
		assert_eq!(Shape::parse(""), Ok(None));
		assert!(Shape::parse("triangle").is_err());
		assert!(Shape::parse("blinking-none").is_err());
	}

	#[test]
	fn unset_or_invalid_falls_back() {
		assert_eq!(configured(None, Shape::BLINKING_BAR), Some(Shape::BLINKING_BAR));
		assert_eq!(configured(Some("nope"), Shape::DEFAULT), Some(Shape::DEFAULT));
		assert_eq!(configured(Some("none"), Shape::BLINKING_BAR), None);
		assert_eq!(configured(Some("underline"), Shape::BLINKING_BAR), Some(Shape(4)));
	}
}
