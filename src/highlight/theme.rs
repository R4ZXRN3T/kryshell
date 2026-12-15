//! Colors, configurable through `KRYSHELL_COLOR_*` variables. The defaults are
//! fish's, except for options, which get their own color instead of the
//! parameter color.

use super::lexer::{Mark, Role};
use nu_ansi_term::{Color, Style};

pub const PREFIX: &str = "KRYSHELL_COLOR_";

/// Everything that has a color. The roles of [`Role`] come first, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
	Role(Role),
	ValidPath,
	Autosuggestion,
	Selection,
	SearchMatch,
}

const SLOT_COUNT: usize = Role::COUNT + 4;

const ROLES: [Role; Role::COUNT] = [
	Role::Normal,
	Role::Command,
	Role::Builtin,
	Role::Function,
	Role::Keyword,
	Role::Error,
	Role::Param,
	Role::Option,
	Role::Quote,
	Role::Variable,
	Role::Operator,
	Role::Escape,
	Role::Redirection,
	Role::End,
	Role::Comment,
];

impl Slot {
	fn all() -> impl Iterator<Item = Slot> {
		ROLES.into_iter().map(Slot::Role).chain([
			Slot::ValidPath,
			Slot::Autosuggestion,
			Slot::Selection,
			Slot::SearchMatch,
		])
	}

	fn index(self) -> usize {
		match self {
			Slot::Role(role) => role as usize,
			Slot::ValidPath => Role::COUNT,
			Slot::Autosuggestion => Role::COUNT + 1,
			Slot::Selection => Role::COUNT + 2,
			Slot::SearchMatch => Role::COUNT + 3,
		}
	}

	/// The variable name, without [`PREFIX`].
	fn suffix(self) -> &'static str {
		match self {
			Slot::Role(role) => match role {
				Role::Normal => "NORMAL",
				Role::Command => "COMMAND",
				Role::Builtin => "BUILTIN",
				Role::Function => "FUNCTION",
				Role::Keyword => "KEYWORD",
				Role::Error => "ERROR",
				Role::Param => "PARAM",
				Role::Option => "OPTION",
				Role::Quote => "QUOTE",
				Role::Variable => "VARIABLE",
				Role::Operator => "OPERATOR",
				Role::Escape => "ESCAPE",
				Role::Redirection => "REDIRECTION",
				Role::End => "END",
				Role::Comment => "COMMENT",
			},
			Slot::ValidPath => "VALID_PATH",
			Slot::Autosuggestion => "AUTOSUGGESTION",
			Slot::Selection => "SELECTION",
			Slot::SearchMatch => "SEARCH_MATCH",
		}
	}

	/// When unset, the slot takes the (possibly configured) style of this one.
	fn fallback(self) -> Option<Slot> {
		match self {
			Slot::Role(Role::Builtin | Role::Function | Role::Keyword) => Some(Slot::Role(Role::Command)),
			Slot::Role(Role::Variable) => Some(Slot::Role(Role::Operator)),
			_ => None,
		}
	}

	/// The default of a slot without fallback.
	fn default_style(self) -> Style {
		let fg = |color| Style::new().fg(color);
		match self {
			Slot::Role(role) => match role {
				Role::Error => fg(Color::LightRed),
				Role::Param => fg(Color::Cyan),
				// Distinct from parameters, unlike in fish.
				Role::Option => fg(Color::Purple),
				Role::Quote => fg(Color::Yellow),
				Role::Operator | Role::Escape => fg(Color::LightCyan),
				Role::Redirection => fg(Color::Cyan).bold(),
				Role::End => fg(Color::Green),
				Role::Comment => fg(Color::Red),
				// Normal, and command names: the terminal's own color.
				_ => Style::new(),
			},
			Slot::ValidPath => Style::new().underline(),
			Slot::Autosuggestion => fg(Color::DarkGray),
			Slot::Selection | Slot::SearchMatch => fg(Color::White).on(Color::DarkGray).bold(),
		}
	}
}

#[derive(Clone)]
pub struct Theme {
	styles: [Style; SLOT_COUNT],
}

impl Default for Theme {
	fn default() -> Self {
		Self::load(|_| None)
	}
}

impl Theme {
	/// The default theme, with every `KRYSHELL_COLOR_<NAME>` that `get` returns
	/// and that parses applied.
	pub fn load(get: impl Fn(&str) -> Option<String>) -> Self {
		let configured: Vec<Option<Style>> = Slot::all()
			.map(|slot| get(&format!("{PREFIX}{}", slot.suffix())).and_then(|v| parse(&v)))
			.collect();
		let resolve = |slot: Slot| -> Style {
			configured[slot.index()]
				.or_else(|| {
					slot.fallback()
						.map(|f| configured[f.index()].unwrap_or_else(|| f.default_style()))
				})
				.unwrap_or_else(|| slot.default_style())
		};
		let mut styles = [Style::new(); SLOT_COUNT];
		for slot in Slot::all() {
			styles[slot.index()] = resolve(slot);
		}
		Self { styles }
	}

	fn get(&self, slot: Slot) -> Style {
		self.styles[slot.index()]
	}

	pub fn style(&self, mark: Mark) -> Style {
		let style = self.get(Slot::Role(mark.role));
		if mark.valid_path {
			overlay(style, self.get(Slot::ValidPath))
		} else {
			style
		}
	}

	pub fn autosuggestion(&self) -> Style {
		self.get(Slot::Autosuggestion)
	}

	/// Selected text (Shift+arrows).
	pub fn selection(&self) -> Style {
		self.get(Slot::Selection)
	}

	/// The selected entry of the completion menu.
	pub fn search_match(&self) -> Style {
		self.get(Slot::SearchMatch)
	}
}

/// `base` with the colors and attributes set in `top`.
fn overlay(base: Style, top: Style) -> Style {
	Style {
		foreground: top.foreground.or(base.foreground),
		background: top.background.or(base.background),
		is_bold: base.is_bold || top.is_bold,
		is_dimmed: base.is_dimmed || top.is_dimmed,
		is_italic: base.is_italic || top.is_italic,
		is_underline: base.is_underline || top.is_underline,
		is_blink: base.is_blink || top.is_blink,
		is_reverse: base.is_reverse || top.is_reverse,
		is_hidden: base.is_hidden || top.is_hidden,
		is_strikethrough: base.is_strikethrough || top.is_strikethrough,
		prefix_with_reset: base.prefix_with_reset,
	}
}

/// Parses a fish-style color spec: a foreground color and attributes, e.g.
/// `blue`, `brred --bold`, `#ff8800 -u`, `214 --background=black`.
///
/// Colors: `black red green yellow blue magenta purple cyan white`, each also as
/// `br…` (bright), `normal`/`--reset` (the terminal's color), a number from 0
/// to 255, or hex `#rgb` / `#rrggbb` (`#` optional).
/// Attributes: `--bold`/`-o`, `--dim`/`-d`, `--italics`/`-i`, `--underline`/`-u`,
/// `--reverse`/`-r`, `--background=COLOR`/`-b COLOR`.
pub fn parse(spec: &str) -> Option<Style> {
	let mut style = Style::new();
	let mut tokens = spec.split_whitespace();
	while let Some(token) = tokens.next() {
		match token {
			"--bold" | "-o" => style.is_bold = true,
			"--dim" | "-d" => style.is_dimmed = true,
			"--italics" | "--italic" | "-i" => style.is_italic = true,
			"--underline" | "-u" => style.is_underline = true,
			"--reverse" | "-r" => style.is_reverse = true,
			"--reset" => {}
			"--background" | "-b" => style.background = Some(color(tokens.next()?)?),
			_ => {
				if let Some(bg) = token.strip_prefix("--background=") {
					style.background = Some(color(bg)?);
				} else if token.eq_ignore_ascii_case("normal") || token.eq_ignore_ascii_case("reset") {
					// The terminal's own color.
				} else if style.foreground.is_none() {
					style.foreground = Some(color(token)?);
				} else {
					return None;
				}
			}
		}
	}
	Some(style)
}

fn color(name: &str) -> Option<Color> {
	let name = name.to_ascii_lowercase();
	if let Ok(n) = name.parse::<u8>() {
		return Some(Color::Fixed(n));
	}
	if let Some(hex) = name.strip_prefix('#') {
		return hex_color(hex);
	}
	let (bright, base) = match name.strip_prefix("bright") {
		Some(base) => (true, base.trim_start_matches(['-', '_'])),
		None => match name.strip_prefix("br") {
			Some(base) => (true, base),
			None => (false, name.as_str()),
		},
	};
	let color = match (base, bright) {
		("black", false) => Color::Black,
		("black", true) => Color::DarkGray,
		("red", false) => Color::Red,
		("red", true) => Color::LightRed,
		("green", false) => Color::Green,
		("green", true) => Color::LightGreen,
		("yellow", false) => Color::Yellow,
		("yellow", true) => Color::LightYellow,
		("blue", false) => Color::Blue,
		("blue", true) => Color::LightBlue,
		("magenta" | "purple", false) => Color::Purple,
		("magenta" | "purple", true) => Color::LightPurple,
		("cyan", false) => Color::Cyan,
		("cyan", true) => Color::LightCyan,
		("white", false) => Color::White,
		("white", true) => Color::LightGray,
		// fish-style hex without `#`.
		(_, false) => return hex_color(base),
		(_, true) => return None,
	};
	Some(color)
}

fn hex_color(hex: &str) -> Option<Color> {
	if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
		return None;
	}
	let digit = |i: usize, len: usize| u8::from_str_radix(&hex[i..i + len], 16).ok();
	match hex.len() {
		3 => Some(Color::Rgb(digit(0, 1)? * 17, digit(1, 1)? * 17, digit(2, 1)? * 17)),
		6 => Some(Color::Rgb(digit(0, 2)?, digit(2, 2)?, digit(4, 2)?)),
		_ => None,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn mark(role: Role) -> Mark {
		Mark {
			role,
			valid_path: false,
		}
	}

	#[test]
	fn parses_specs() {
		assert_eq!(parse("blue"), Some(Style::new().fg(Color::Blue)));
		assert_eq!(parse("brred --bold"), Some(Style::new().fg(Color::LightRed).bold()));
		assert_eq!(parse("bright-red"), Some(Style::new().fg(Color::LightRed)));
		assert_eq!(
			parse("#ff8800 -u"),
			Some(Style::new().fg(Color::Rgb(255, 136, 0)).underline())
		);
		assert_eq!(parse("f80"), Some(Style::new().fg(Color::Rgb(255, 136, 0))));
		assert_eq!(
			parse("214 -b black"),
			Some(Style::new().fg(Color::Fixed(214)).on(Color::Black))
		);
		assert_eq!(parse("--background=white"), Some(Style::new().on(Color::White)));
		assert_eq!(parse("normal"), Some(Style::new()));
		assert_eq!(parse("--reset"), Some(Style::new()));
		assert_eq!(parse("--underline"), Some(Style::new().underline()));
		assert_eq!(parse("chartreuse"), None);
		assert_eq!(parse("red blue"), None);
		assert_eq!(parse("-b"), None);
	}

	#[test]
	fn fish_defaults() {
		let theme = Theme::default();
		assert_eq!(theme.style(mark(Role::Command)), Style::new());
		assert_eq!(theme.style(mark(Role::Builtin)), Style::new());
		assert_eq!(theme.style(mark(Role::Error)), Style::new().fg(Color::LightRed));
		assert_eq!(theme.style(mark(Role::Param)), Style::new().fg(Color::Cyan));
		assert_ne!(theme.style(mark(Role::Option)), theme.style(mark(Role::Param)));
		assert_eq!(
			theme.style(mark(Role::Redirection)),
			Style::new().fg(Color::Cyan).bold()
		);
		assert_eq!(theme.autosuggestion(), Style::new().fg(Color::DarkGray));
	}

	#[test]
	fn overrides_and_fallbacks() {
		let theme = Theme::load(|name| match name {
			"KRYSHELL_COLOR_COMMAND" => Some("blue".to_owned()),
			"KRYSHELL_COLOR_FUNCTION" => Some("green".to_owned()),
			"KRYSHELL_COLOR_OPTION" => Some("brblack".to_owned()),
			"KRYSHELL_COLOR_PARAM" => Some("not a color".to_owned()),
			"KRYSHELL_COLOR_VALID_PATH" => Some("--bold".to_owned()),
			_ => None,
		});
		assert_eq!(theme.style(mark(Role::Command)), Style::new().fg(Color::Blue));
		// Unset: falls back to the configured command color.
		assert_eq!(theme.style(mark(Role::Builtin)), Style::new().fg(Color::Blue));
		assert_eq!(theme.style(mark(Role::Keyword)), Style::new().fg(Color::Blue));
		assert_eq!(theme.style(mark(Role::Function)), Style::new().fg(Color::Green));
		assert_eq!(theme.style(mark(Role::Option)), Style::new().fg(Color::DarkGray));
		// Invalid: the default.
		let path = Mark {
			role: Role::Param,
			valid_path: true,
		};
		assert_eq!(theme.style(path), Style::new().fg(Color::Cyan).bold());
	}
}
