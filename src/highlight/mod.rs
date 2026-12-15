//! Fish-style syntax highlighting of the command line, with options (`-x`,
//! `--long`) in their own color like in PowerShell.
//!
//! * Command names are checked as you type: unknown ones are red.
//! * Arguments naming an existing file are underlined; so is the argument being
//!   typed while it's the beginning of a file name.
//!
//! Colors come from shell variables, read before each prompt (so `export` isn't
//! needed). Each takes a fish-style spec such as `blue`, `brred --bold`,
//! `#ff8800 --underline`, `214` or `normal`; see [`theme::parse`]. An unset or
//! invalid variable means the default, which is fish's, except for options.
//!
//! | Variable                         | Colors                               | Default                          |
//! |----------------------------------|--------------------------------------|----------------------------------|
//! | `KRYSHELL_COLOR_NORMAL`          | anything else                        | terminal color                   |
//! | `KRYSHELL_COLOR_COMMAND`         | programs                             | terminal color                   |
//! | `KRYSHELL_COLOR_BUILTIN`         | builtins                             | `KRYSHELL_COLOR_COMMAND`         |
//! | `KRYSHELL_COLOR_FUNCTION`        | functions and aliases                | `KRYSHELL_COLOR_COMMAND`         |
//! | `KRYSHELL_COLOR_KEYWORD`         | `if`, `for`, `do`, `{`, `[[`, …      | `KRYSHELL_COLOR_COMMAND`         |
//! | `KRYSHELL_COLOR_ERROR`           | unknown commands, stray `)`          | `brred`                          |
//! | `KRYSHELL_COLOR_PARAM`           | arguments                            | `cyan`                           |
//! | `KRYSHELL_COLOR_OPTION`          | arguments starting with `-` / `--`   | `magenta`                        |
//! | `KRYSHELL_COLOR_QUOTE`           | quoted text, heredoc bodies          | `yellow`                         |
//! | `KRYSHELL_COLOR_REDIRECTION`     | `\|`, `>file`, `2>&1`, `<<EOF`       | `cyan --bold`                    |
//! | `KRYSHELL_COLOR_END`             | `;`, `&`, `&&`, `\|\|`               | `green`                          |
//! | `KRYSHELL_COLOR_OPERATOR`        | `$(…)`, globs, `~`, `=`              | `brcyan`                         |
//! | `KRYSHELL_COLOR_VARIABLE`        | `$var`, `${…}`, assigned names       | `KRYSHELL_COLOR_OPERATOR`        |
//! | `KRYSHELL_COLOR_ESCAPE`          | backslash escapes                    | `brcyan`                         |
//! | `KRYSHELL_COLOR_COMMENT`         | `# comments`                         | `red`                            |
//! | `KRYSHELL_COLOR_VALID_PATH`      | added to existing paths              | `--underline`                    |
//! | `KRYSHELL_COLOR_AUTOSUGGESTION`  | the suggestion after the cursor      | `brblack`                        |
//! | `KRYSHELL_COLOR_SELECTION`       | selected text (Shift+arrows)         | `white --bold --background=brblack` |
//! | `KRYSHELL_COLOR_SEARCH_MATCH`    | selected completion (read at startup); its background also marks the completion shown in the line | `white --bold --background=brblack` |

mod lexer;
pub mod theme;

use crate::completion::menu::PreviewRange;
use crate::shell::Shell;
use brush_core::sys::fs::PathExt as _;
use lexer::{CommandKind, Lookup, Mark};
use reedline::StyledText;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use theme::Theme;

/// What highlighting knows about the shell; refreshed by the REPL before each prompt.
#[derive(Default)]
pub struct HighlightState {
	theme: Theme,
	cwd: PathBuf,
	home: Option<PathBuf>,
	path: Vec<PathBuf>,
	/// Builtins, functions and aliases.
	names: HashMap<String, CommandKind>,
	/// PATH lookups made since the last refresh.
	found: HashMap<String, bool>,
}

pub type SharedHighlightState = Arc<Mutex<HighlightState>>;

impl HighlightState {
	pub fn theme(&self) -> &Theme {
		&self.theme
	}

	pub fn refresh(&mut self, shell: &Shell) {
		self.theme = Theme::load(|name| shell.env_str(name).map(|v| v.into_owned()));
		self.cwd = shell.working_dir().to_path_buf();
		self.home = shell
			.env_str("HOME")
			.filter(|h| !h.is_empty())
			.map(|h| PathBuf::from(&*h))
			.or_else(|| etcetera::home_dir().ok());
		self.path = shell
			.env_str("PATH")
			.map(|p| brush_core::sys::fs::split_paths(&*p).collect())
			.unwrap_or_default();

		// Later entries win, like in bash: alias, function, builtin.
		self.names.clear();
		let shims = shell.builtin_state::<crate::utils::UtilState>();
		for (name, builtin) in shell.builtins().iter() {
			if builtin.is_enabled() {
				// coreutils/busybox applets are programs, even if run through a builtin.
				let is_shim = shims.is_some_and(|s| s.is_shim(name));
				let kind = if is_shim {
					CommandKind::External
				} else {
					CommandKind::Builtin
				};
				self.names.insert(name.to_owned(), kind);
			}
		}
		let functions = shell.funcs().iter().map(|(name, _)| name).chain(shell.aliases().keys());
		for name in functions {
			self.names.insert(name.clone(), CommandKind::Function);
		}
		// The last command may have installed or removed programs.
		self.found.clear();
	}

	/// `word` as a path: `~` and `~/…` expanded, relative to the working directory.
	fn resolve(&self, word: &str) -> Option<PathBuf> {
		let path = match word.strip_prefix('~') {
			None => Path::new(word),
			Some("") => return self.home.clone(),
			Some(rest) if rest.starts_with('/') || (cfg!(windows) && rest.starts_with('\\')) => {
				return Some(self.home.as_ref()?.join(&rest[1..]));
			}
			// `~user`
			Some(_) => return None,
		};
		Some(self.cwd.join(path))
	}
}

fn is_separator(c: char) -> bool {
	c == '/' || (cfg!(windows) && c == '\\')
}

impl Lookup for HighlightState {
	fn command(&mut self, name: &str) -> Option<CommandKind> {
		if name.is_empty() {
			return None;
		}
		if name.contains(is_separator) {
			let runnable = self.resolve(name).is_some_and(|p| !p.is_dir() && p.executable());
			return runnable.then_some(CommandKind::External);
		}
		if let Some(&kind) = self.names.get(name) {
			return Some(kind);
		}
		let found = match self.found.get(name) {
			Some(&found) => found,
			None => {
				let found = brush_core::pathsearch::search_for_executable(self.path.iter(), name)
					.next()
					.is_some();
				self.found.insert(name.to_owned(), found);
				found
			}
		};
		found.then_some(CommandKind::External)
	}

	fn is_path(&mut self, word: &str, prefix: bool) -> bool {
		let Some(path) = self.resolve(word) else {
			return false;
		};
		if path.symlink_metadata().is_ok() {
			return true;
		}
		if !prefix || word.ends_with(is_separator) {
			return false;
		}
		let (Some(dir), Some(start)) = (path.parent(), path.file_name()) else {
			return false;
		};
		let start = start.to_string_lossy();
		let Ok(entries) = std::fs::read_dir(dir) else {
			return false;
		};
		entries.flatten().any(|entry| {
			let name = entry.file_name();
			let name = name.to_string_lossy();
			if cfg!(windows) {
				name.to_lowercase().starts_with(&start.to_lowercase())
			} else {
				name.starts_with(&*start)
			}
		})
	}
}

pub struct KrshHighlighter {
	state: SharedHighlightState,
	/// Text a completion was put in for (see [`crate::completion::menu`]); it
	/// gets the background of `KRYSHELL_COLOR_SEARCH_MATCH`.
	preview: PreviewRange,
}

impl KrshHighlighter {
	pub fn new(state: SharedHighlightState, preview: PreviewRange) -> Self {
		Self { state, preview }
	}
}

impl reedline::Highlighter for KrshHighlighter {
	fn highlight(&self, line: &str, cursor: usize) -> StyledText {
		let mut out = StyledText::new();
		let Ok(mut state) = self.state.lock() else {
			out.push((Default::default(), line.to_owned()));
			return out;
		};
		let marks = lexer::classify(line, cursor, &mut *state);
		let preview = self.preview.lock().ok().and_then(|r| r.clone());
		render(line, &marks, &state.theme, preview)
	}
}

/// Joins runs of equally marked characters into styled strings; `preview`
/// gets a background.
fn render(line: &str, marks: &[Mark], theme: &Theme, preview: Option<Range<usize>>) -> StyledText {
	let background = theme.search_match().background.unwrap_or(nu_ansi_term::Color::DarkGray);
	let style = |(mark, previewed): (Mark, bool)| {
		let style = theme.style(mark);
		if previewed { style.on(background) } else { style }
	};
	let mut out = StyledText::new();
	let mut run: Option<(usize, (Mark, bool))> = None;
	for (i, _) in line.char_indices() {
		let key = (marks[i], preview.as_ref().is_some_and(|r| r.contains(&i)));
		match run {
			Some((_, current)) if current == key => {}
			Some((start, current)) => {
				out.push((style(current), line[start..i].to_owned()));
				run = Some((i, key));
			}
			None => run = Some((i, key)),
		}
	}
	if let Some((start, current)) = run {
		out.push((style(current), line[start..].to_owned()));
	}
	out
}
