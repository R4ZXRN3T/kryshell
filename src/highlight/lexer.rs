//! Classifies every byte of the command line for highlighting.
//!
//! This is a small, forgiving bash lexer: it never fails, because the line is
//! usually only half typed (open quotes, `$(` without `)`, `if` without `fi`).
//! It tracks just enough grammar to know what each word is: a command name, a
//! keyword, an option, an argument, a redirection target, …

/// What a piece of the command line is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
	#[default]
	Normal,
	/// A command name that resolves to a program.
	Command,
	/// A command name that resolves to a builtin.
	Builtin,
	/// A command name that resolves to a function or alias, and the name in a
	/// function definition.
	Function,
	/// A reserved word (`if`, `for`, `do`, `{`, `[[`, …).
	Keyword,
	/// A command name that doesn't resolve, or a stray `)`.
	Error,
	/// An ordinary argument.
	Param,
	/// An argument starting with `-` or `--`.
	Option,
	/// Quoted text, and heredoc bodies.
	Quote,
	/// `$name`, `${…}`, and the name in `name=value`.
	Variable,
	/// `$(`, `)`, `*`, `?`, `~`, `=` of assignments, `|` in case patterns, …
	Operator,
	/// Backslash escapes.
	Escape,
	/// `|`, `>`, `2>&1`, `<<EOF`, and redirection targets.
	Redirection,
	/// Command separators: `;`, `&`, `&&`, `||`.
	End,
	Comment,
}

impl Role {
	pub const COUNT: usize = Role::Comment as usize + 1;
}

/// The classification of one byte.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mark {
	pub role: Role,
	/// Part of an argument that names an existing file (or the beginning of one).
	pub valid_path: bool,
}

/// What a command name runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandKind {
	/// A program on PATH or at a path.
	External,
	Builtin,
	/// A function or alias.
	Function,
}

/// An answer that isn't known yet (it's being looked up in the background).
/// The word keeps the highlighting it had before, so it doesn't flicker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unknown;

/// What the lexer needs to know about the outside world.
pub trait Lookup {
	/// What `name` runs, or `None` if it can't be run.
	fn command(&mut self, name: &str) -> Result<Option<CommandKind>, Unknown>;
	/// Whether `word` names an existing path, or, if `prefix`, the beginning of one.
	fn is_path(&mut self, word: &str, prefix: bool) -> Result<bool, Unknown>;
}

/// The shell's reserved words.
const KEYWORDS: [&str; 22] = [
	"if", "then", "else", "elif", "fi", "case", "esac", "for", "select", "while", "until", "do", "done", "in",
	"function", "time", "{", "}", "!", "[[", "]]", "coproc",
];

/// Redirection operators, longest first.
const REDIRECTIONS: [&str; 12] = ["<<<", "<<-", "<<", "<>", "<&", "<", ">>", ">&", ">|", ">", "&>>", "&>"];

/// Classifies each byte of `line`. `cursor` is a byte offset; the word ending
/// there is also underlined if it's the beginning of a path (it's being typed).
/// `previous` is the last classification (of the line before the last edit):
/// a word whose lookup is [`Unknown`] keeps what it had there.
pub fn classify(line: &str, cursor: usize, lookup: &mut dyn Lookup, previous: &[Mark]) -> Vec<Mark> {
	let mut lexer = Lexer {
		s: line,
		pos: 0,
		marks: vec![Mark::default(); line.len()],
		cursor,
		lookup,
		previous,
		in_backtick: false,
	};
	while lexer.pos < line.len() {
		lexer.program(None);
		// Only reached on a stray backtick; carry on after it.
		if lexer.pos < line.len() {
			lexer.mark(1, Role::Error);
		}
	}
	lexer.marks
}

/// What the next word is, when the grammar says so.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pending {
	None,
	/// The target of a redirection; `Some(strip_tabs)` for a heredoc delimiter.
	Redirect(Option<bool>),
	/// The variable of `for` / `select`.
	LoopVar,
	/// The word after `case`.
	CaseWord,
	/// Possibly `in` (after `for x` or `case word`).
	In {
		case: bool,
	},
	/// The name after `function`.
	FuncName,
}

/// Parser state for one (possibly nested) program.
struct State {
	/// The next word is a command name.
	command: bool,
	/// After `sudo`, `command`, `time`, …: their arguments, up to the wrapped command.
	wrapper: Option<crate::wrappers::Args>,
	pending: Pending,
	/// Open `(` subshells.
	depth: usize,
	/// Open `case … esac`.
	cases: usize,
	/// Reading case patterns (`a|b)`).
	pattern: bool,
	/// Inside `[[ … ]]`.
	test: bool,
	/// Heredocs whose body starts at the next newline: delimiter, strip tabs.
	heredocs: Vec<(String, bool)>,
}

impl State {
	fn new() -> Self {
		Self {
			command: true,
			wrapper: None,
			pending: Pending::None,
			depth: 0,
			cases: 0,
			pattern: false,
			test: false,
			heredocs: Vec::new(),
		}
	}

	/// After `;`, `&&`, `|`, a newline, …: a new command starts.
	fn new_command(&mut self) {
		self.command = true;
		self.wrapper = None;
		self.pending = Pending::None;
		self.test = false;
	}
}

/// A scanned word.
struct Word {
	start: usize,
	end: usize,
	/// Unquoted, unescaped text with no special meaning; these get the word's role.
	plain: Vec<(usize, usize)>,
	/// The word's value, if it has no expansions.
	literal: Option<String>,
}

struct Lexer<'a, 'l> {
	s: &'a str,
	pos: usize,
	marks: Vec<Mark>,
	cursor: usize,
	lookup: &'l mut dyn Lookup,
	/// See [`classify`].
	previous: &'l [Mark],
	/// Inside `` `…` ``, where a backtick ends the substitution.
	in_backtick: bool,
}

fn ends_word(c: char) -> bool {
	c.is_whitespace() || matches!(c, ';' | '&' | '|' | '<' | '>' | '(' | ')')
}

fn is_name_start(c: char) -> bool {
	c.is_ascii_alphabetic() || c == '_'
}

fn is_name_char(c: char) -> bool {
	c.is_ascii_alphanumeric() || c == '_'
}

/// Length of `name=`, `name+=` or `name[…]=` at the start of `s`.
fn assignment_prefix(s: &str) -> Option<usize> {
	let mut chars = s.char_indices().peekable();
	if !chars.next().is_some_and(|(_, c)| is_name_start(c)) {
		return None;
	}
	while let Some(&(i, c)) = chars.peek() {
		match c {
			c if is_name_char(c) => {
				chars.next();
			}
			'[' => {
				let close = s[i..].find(']')? + i;
				return match &s[close + 1..] {
					rest if rest.starts_with('=') => Some(close + 2),
					rest if rest.starts_with("+=") => Some(close + 3),
					_ => None,
				};
			}
			'=' => return Some(i + 1),
			'+' if s[i + 1..].starts_with('=') => return Some(i + 2),
			_ => return None,
		}
	}
	None
}

impl Lexer<'_, '_> {
	fn rest(&self) -> &str {
		&self.s[self.pos..]
	}

	fn peek(&self) -> Option<char> {
		self.rest().chars().next()
	}

	fn peek_at(&self, offset: usize) -> Option<char> {
		self.s.get(self.pos + offset..)?.chars().next()
	}

	fn starts_with(&self, prefix: &str) -> bool {
		self.rest().starts_with(prefix)
	}

	/// Marks the next `len` bytes and moves past them.
	fn mark(&mut self, len: usize, role: Role) {
		let end = (self.pos + len).min(self.s.len());
		self.mark_range(self.pos, end, role);
		self.pos = end;
	}

	/// Marks the next character.
	fn mark_char(&mut self, role: Role) {
		let len = self.peek().map_or(0, char::len_utf8);
		self.mark(len, role);
	}

	fn mark_range(&mut self, start: usize, end: usize, role: Role) {
		for mark in &mut self.marks[start..end] {
			mark.role = role;
		}
	}

	/// A list of commands, up to the end of input or (inside a substitution)
	/// the unmatched `close` character, which is left for the caller.
	fn program(&mut self, close: Option<char>) {
		let mut st = State::new();
		loop {
			self.blanks();
			let Some(c) = self.peek() else { return };
			let before = self.pos;
			match c {
				'\n' => {
					self.pos += 1;
					self.heredoc_bodies(&mut st.heredocs);
					st.new_command();
				}
				'#' => {
					let len = self.rest().find('\n').unwrap_or(self.rest().len());
					self.mark(len, Role::Comment);
				}
				'&' | '|' if st.test && (self.starts_with("&&") || self.starts_with("||")) => {
					self.mark(2, Role::Operator)
				}
				'<' | '>' | '(' | ')' if st.test => self.mark(1, Role::Operator),
				';' => {
					let len = [";;&", ";;", ";&"]
						.iter()
						.find(|op| self.starts_with(op))
						.map_or(1, |op| op.len());
					self.mark(len, Role::End);
					st.new_command();
					if len > 1 && st.cases > 0 {
						st.pattern = true;
					}
				}
				'&' if self.starts_with("&>") => self.redirection(&mut st),
				'&' => {
					let len = if self.starts_with("&&") { 2 } else { 1 };
					self.mark(len, Role::End);
					st.new_command();
				}
				'|' if st.pattern => self.mark(1, Role::Operator),
				'|' if self.starts_with("||") => {
					self.mark(2, Role::End);
					st.new_command();
				}
				// Pipes count as redirections, like in fish.
				'|' => {
					let len = if self.starts_with("|&") { 2 } else { 1 };
					self.mark(len, Role::Redirection);
					st.new_command();
				}
				'(' if self.starts_with("((") && (st.command || st.pending == Pending::LoopVar) => {
					// `(( i++ ))`, `for (( … ))`
					self.arithmetic(2);
					st.pending = Pending::None;
					st.command = false;
				}
				'(' => {
					self.mark(1, Role::Operator);
					// The optional `(` before a case pattern.
					if !st.pattern {
						st.depth += 1;
						st.new_command();
					}
				}
				')' if st.pattern => {
					self.mark(1, Role::Operator);
					st.pattern = false;
					st.new_command();
				}
				')' if st.depth > 0 => {
					self.mark(1, Role::Operator);
					st.depth -= 1;
					st.command = false;
				}
				')' if close == Some(')') => return,
				')' => self.mark(1, Role::Error),
				'`' if self.in_backtick => return,
				'<' | '>' if self.peek_at(1) == Some('(') => {
					// Process substitution: an argument.
					self.substitution(2, ')');
					st.command = false;
					st.pending = Pending::None;
				}
				'<' | '>' => self.redirection(&mut st),
				c if c.is_ascii_digit() && self.at_fd_redirection() => self.redirection(&mut st),
				_ => self.word(&mut st),
			}
			if self.pos == before {
				// Never get stuck on something unexpected.
				self.mark_char(Role::Error);
			}
		}
	}

	/// Skips spaces, tabs and line continuations.
	fn blanks(&mut self) {
		loop {
			match self.peek() {
				Some(' ' | '\t' | '\r') => self.pos += 1,
				Some('\\') if self.peek_at(1) == Some('\n') => self.mark(2, Role::Escape),
				_ => return,
			}
		}
	}

	/// `2>`, `10<`: digits directly followed by a redirection operator.
	fn at_fd_redirection(&self) -> bool {
		let digits = self.rest().bytes().take_while(u8::is_ascii_digit).count();
		matches!(self.rest().as_bytes().get(digits), Some(b'<' | b'>'))
	}

	fn redirection(&mut self, st: &mut State) {
		let start = self.pos;
		self.pos += self.rest().bytes().take_while(u8::is_ascii_digit).count();
		let Some(op) = REDIRECTIONS.iter().find(|op| self.starts_with(op)) else {
			self.pos = start;
			return;
		};
		self.pos += op.len();
		self.mark_range(start, self.pos, Role::Redirection);

		// `2>&1`, `<&-`: the target is a descriptor, part of the operator.
		if matches!(*op, ">&" | "<&") {
			let digits = self.rest().bytes().take_while(u8::is_ascii_digit).count();
			let len = if digits > 0 {
				digits + usize::from(self.peek_at(digits) == Some('-'))
			} else {
				usize::from(self.peek() == Some('-'))
			};
			let ends = self.peek_at(len).is_none_or(ends_word);
			if len > 0 && ends {
				self.mark(len, Role::Redirection);
				return;
			}
		}
		st.pending = Pending::Redirect(match *op {
			"<<" => Some(false),
			"<<-" => Some(true),
			_ => None,
		});
	}

	/// Colors heredoc bodies, which start after the newline that was just read.
	fn heredoc_bodies(&mut self, heredocs: &mut Vec<(String, bool)>) {
		for (delimiter, strip_tabs) in heredocs.drain(..) {
			while self.pos < self.s.len() {
				let line_len = self.rest().find('\n').unwrap_or(self.rest().len());
				let line = &self.rest()[..line_len];
				let line = if strip_tabs {
					line.trim_start_matches('\t')
				} else {
					line
				};
				if line == delimiter {
					self.mark(line_len, Role::Redirection);
					self.pos = (self.pos + 1).min(self.s.len());
					break;
				}
				self.mark(line_len + 1, Role::Quote);
			}
		}
	}

	/// A word: a command name, keyword, assignment, argument, …
	fn word(&mut self, st: &mut State) {
		if st.command
			&& st.pending == Pending::None
			&& !st.pattern
			&& let Some(len) = assignment_prefix(self.rest())
		{
			self.assignment(len);
			return;
		}

		let word = self.scan_word();
		let text = &self.s[word.start..word.end];
		// Keywords and `in` only count unquoted.
		let bare = word.literal.as_deref() == Some(text);
		let mut valid_path_candidate = false;
		let mut function_definition = false;

		let role = if st.pattern {
			if bare && text == "esac" {
				st.cases = st.cases.saturating_sub(1);
				st.pattern = false;
				st.command = false;
				Role::Keyword
			} else {
				Role::Param
			}
		} else {
			match std::mem::replace(&mut st.pending, Pending::None) {
				Pending::Redirect(heredoc) => {
					if let Some(strip_tabs) = heredoc {
						// Quotes around the delimiter don't belong to it.
						let delimiter = word.literal.clone().unwrap_or_else(|| text.replace(['\'', '"'], ""));
						st.heredocs.push((delimiter, strip_tabs));
					} else {
						valid_path_candidate = true;
					}
					Role::Redirection
				}
				Pending::LoopVar => {
					st.pending = Pending::In { case: false };
					Role::Variable
				}
				Pending::CaseWord => {
					st.pending = Pending::In { case: true };
					Role::Param
				}
				Pending::In { case } if bare && text == "in" => {
					if case {
						st.cases += 1;
						st.pattern = true;
					}
					st.command = false;
					Role::Keyword
				}
				Pending::In { case: false } if bare && text == "do" => {
					st.command = true;
					Role::Keyword
				}
				Pending::FuncName => {
					function_definition = true;
					Role::Function
				}
				_ if st.command && bare && KEYWORDS.contains(&text) => {
					match text {
						"for" | "select" => st.pending = Pending::LoopVar,
						"case" => st.pending = Pending::CaseWord,
						"function" => st.pending = Pending::FuncName,
						_ => {}
					}
					match text {
						"for" | "select" | "case" | "function" => st.command = false,
						"[[" => {
							st.test = true;
							st.command = false;
						}
						"}" | "fi" | "done" | "esac" => st.command = false,
						_ => {}
					}
					Role::Keyword
				}
				_ if st.test && bare && text == "]]" => {
					st.test = false;
					Role::Keyword
				}
				_ if st.command
					|| st.wrapper.as_mut().is_some_and(|args| {
						args.next(word.literal.as_deref().unwrap_or(text)) == crate::wrappers::Arg::Command
					}) =>
				{
					st.command = false;
					st.wrapper = word.literal.as_deref().and_then(crate::wrappers::Args::start);
					function_definition = self.defines_function();
					match word.literal.as_deref() {
						_ if function_definition => Role::Function,
						// Contains expansions: can't tell.
						None => Role::Command,
						Some(name) => match self.lookup.command(name) {
							Ok(Some(CommandKind::External)) => Role::Command,
							Ok(Some(CommandKind::Builtin)) => Role::Builtin,
							Ok(Some(CommandKind::Function)) => Role::Function,
							Ok(None) => Role::Error,
							// Keep the color it had (e.g. red while typing an unknown
							// name), so it doesn't flash before the answer comes.
							// With nothing to go by, a single character is taken
							// to be unknown (hardly any programs are named like
							// that), so the first key of a line is already red.
							Err(Unknown) => self
								.previous
								.get(word.start)
								.map(|m| m.role)
								.filter(|r| matches!(r, Role::Command | Role::Builtin | Role::Function | Role::Error))
								.unwrap_or(if name.chars().count() == 1 {
									Role::Error
								} else {
									Role::Command
								}),
						},
					}
				}
				// PowerShell-style: options stand out from other arguments.
				_ if text.starts_with('-') && text != "-" => Role::Option,
				_ => {
					valid_path_candidate = true;
					Role::Param
				}
			}
		};

		for &(start, end) in &word.plain {
			self.mark_range(start, end, role);
		}
		if function_definition {
			// `name()` (or `function name`, where `()` is optional): the body follows.
			if self.defines_function() {
				let len = self.rest().find(')').map_or(0, |i| i + 1);
				self.mark(len, Role::Operator);
			}
			st.command = true;
		}
		if valid_path_candidate
			&& let Some(literal) = word.literal.as_deref()
			&& !literal.is_empty()
			&& self
				.lookup
				.is_path(literal, word.end == self.cursor)
				.unwrap_or_else(|Unknown| self.previous.get(word.start).is_some_and(|m| m.valid_path))
		{
			for mark in &mut self.marks[word.start..word.end] {
				mark.valid_path = true;
			}
		}
	}

	/// `name=value`, `name+=value`, `name[i]=value`, `name=(a b c)`. `len`
	/// covers everything up to and including the `=`.
	fn assignment(&mut self, len: usize) {
		let op_len = if self.s[..self.pos + len].ends_with("+=") { 2 } else { 1 };
		self.mark(len - op_len, Role::Variable);
		self.mark(op_len, Role::Operator);
		if self.peek() == Some('(') {
			self.array_literal();
			return;
		}
		let value = self.scan_word();
		for (start, end) in value.plain {
			self.mark_range(start, end, Role::Param);
		}
	}

	/// `(a b c)` after `name=`.
	fn array_literal(&mut self) {
		self.mark(1, Role::Operator);
		loop {
			while self.peek().is_some_and(char::is_whitespace) {
				self.pos += 1;
			}
			match self.peek() {
				None => return,
				Some(')') => return self.mark(1, Role::Operator),
				Some(c) if ends_word(c) => self.mark_char(Role::Error),
				Some(_) => {
					let word = self.scan_word();
					for (start, end) in word.plain {
						self.mark_range(start, end, Role::Param);
					}
				}
			}
		}
	}

	/// Whether a `()` follows, making the word just read a function definition.
	fn defines_function(&self) -> bool {
		let rest = self.rest().trim_start_matches([' ', '\t']);
		rest.strip_prefix('(')
			.is_some_and(|r| r.trim_start_matches([' ', '\t']).starts_with(')'))
	}

	/// Reads one word, marking its quotes, escapes and expansions.
	fn scan_word(&mut self) -> Word {
		let start = self.pos;
		let mut plain: Vec<(usize, usize)> = Vec::new();
		let mut literal = Some(String::new());

		while let Some(c) = self.peek() {
			match c {
				c if ends_word(c) => break,
				'`' if self.in_backtick => break,
				'\\' => {
					let next = self.peek_at(1);
					self.mark(1 + next.map_or(0, char::len_utf8), Role::Escape);
					if let (Some(lit), Some(next)) = (&mut literal, next)
						&& next != '\n'
					{
						lit.push(next);
					}
				}
				'\'' => {
					let close = self.rest()[1..].find('\'').map(|i| i + 1);
					let len = close.map_or(self.rest().len(), |i| i + 1);
					if let Some(lit) = &mut literal {
						lit.push_str(&self.rest()[1..close.unwrap_or(len)]);
					}
					self.mark(len, Role::Quote);
				}
				'"' => self.double_quoted(&mut literal),
				'$' if self.dollar() => literal = None,
				'`' => {
					self.substitution(1, '`');
					literal = None;
				}
				'*' | '?' => {
					self.mark(1, Role::Operator);
					literal = None;
				}
				'~' if self.pos == start => {
					self.mark(1, Role::Operator);
					if let Some(lit) = &mut literal {
						lit.push('~');
					}
				}
				c => {
					let end = self.pos + c.len_utf8();
					match plain.last_mut() {
						Some(last) if last.1 == self.pos => last.1 = end,
						_ => plain.push((self.pos, end)),
					}
					if let Some(lit) = &mut literal {
						lit.push(c);
					}
					self.pos = end;
				}
			}
		}

		Word {
			start,
			end: self.pos,
			plain,
			literal,
		}
	}

	/// `"…"`, with the expansions inside.
	fn double_quoted(&mut self, literal: &mut Option<String>) {
		self.mark(1, Role::Quote);
		while let Some(c) = self.peek() {
			match c {
				'"' => return self.mark(1, Role::Quote),
				'\\' if self
					.peek_at(1)
					.is_some_and(|n| matches!(n, '$' | '`' | '"' | '\\' | '\n')) =>
				{
					if let Some(lit) = literal {
						lit.extend(self.peek_at(1).filter(|&n| n != '\n'));
					}
					self.mark(2, Role::Escape);
				}
				'$' if self.dollar() => *literal = None,
				'`' => {
					self.substitution(1, '`');
					*literal = None;
				}
				c => {
					if let Some(lit) = literal {
						lit.push(c);
					}
					self.mark_char(Role::Quote);
				}
			}
		}
	}

	/// An expansion starting with `$`. Returns false (consuming nothing) if
	/// the `$` is just a literal dollar sign.
	fn dollar(&mut self) -> bool {
		match self.peek_at(1) {
			Some('\'') => {
				// $'…' with backslash escapes.
				self.mark(2, Role::Quote);
				while let Some(c) = self.peek() {
					match c {
						'\'' => return self.mark_then(1, Role::Quote),
						'\\' => {
							let len = 1 + self.peek_at(1).map_or(0, char::len_utf8);
							self.mark(len, Role::Escape);
						}
						_ => self.mark_char(Role::Quote),
					}
				}
			}
			Some('"') => {
				// $"…" (locale translation): an ordinary double-quoted string.
				self.mark(1, Role::Quote);
				self.double_quoted(&mut None);
			}
			Some('(') if self.peek_at(2) == Some('(') => self.arithmetic(3),
			Some('(') => self.substitution(2, ')'),
			Some('{') => {
				let mut depth = 0;
				let mut len = self.rest().len();
				for (i, c) in self.rest().char_indices().skip(1) {
					match c {
						'{' => depth += 1,
						'}' => {
							depth -= 1;
							if depth == 0 {
								len = i + 1;
								break;
							}
						}
						_ => {}
					}
				}
				self.mark(len, Role::Variable);
			}
			Some(c) if is_name_start(c) => {
				let len = 1 + self.rest()[1..].chars().take_while(|&c| is_name_char(c)).count();
				self.mark(len, Role::Variable);
			}
			Some(c) if c.is_ascii_digit() || matches!(c, '@' | '*' | '#' | '?' | '$' | '!' | '-') => {
				self.mark(2, Role::Variable);
			}
			_ => return false,
		}
		true
	}

	fn mark_then(&mut self, len: usize, role: Role) -> bool {
		self.mark(len, role);
		true
	}

	/// `$(…)`, `` `…` ``, `<(…)`: the opener (`open_len` bytes), a nested program,
	/// and the `close` character.
	fn substitution(&mut self, open_len: usize, close: char) {
		self.mark(open_len, Role::Operator);
		let outer = std::mem::replace(&mut self.in_backtick, close == '`');
		self.program(Some(close));
		self.in_backtick = outer;
		if self.peek() == Some(close) {
			self.mark(1, Role::Operator);
		}
	}

	/// `((…))` or `$((…))`; `open_len` is the opener's length.
	fn arithmetic(&mut self, open_len: usize) {
		self.mark(open_len, Role::Operator);
		let mut depth = 0usize;
		while let Some(c) = self.peek() {
			match c {
				')' if depth == 0 => {
					let len = if self.peek_at(1) == Some(')') { 2 } else { 1 };
					return self.mark(len, Role::Operator);
				}
				')' => {
					depth -= 1;
					self.mark(1, Role::Param);
				}
				'(' => {
					depth += 1;
					self.mark(1, Role::Param);
				}
				'$' if self.dollar() => {}
				c if is_name_start(c) => {
					let len = self.rest().chars().take_while(|&c| is_name_char(c)).count();
					self.mark(len, Role::Variable);
				}
				_ => self.mark_char(Role::Param),
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	struct Fake;

	impl Lookup for Fake {
		fn command(&mut self, name: &str) -> Result<std::option::Option<CommandKind>, Unknown> {
			Ok(match name {
				"ls" | "git" | "cat" | "grep" | "sudo" | "/bin/sh" => Some(CommandKind::External),
				"echo" | "command" => Some(CommandKind::Builtin),
				"ll" => Some(CommandKind::Function),
				_ if name.starts_with("slow") => return Err(Unknown),
				_ => None,
			})
		}

		fn is_path(&mut self, word: &str, prefix: bool) -> Result<bool, Unknown> {
			if word.starts_with("slow") {
				return Err(Unknown);
			}
			Ok(word == "src" || word == "Cargo.toml" || (prefix && "Cargo.toml".starts_with(word)))
		}
	}

	/// Knows nothing yet.
	struct FakeSlow;

	impl Lookup for FakeSlow {
		fn command(&mut self, _: &str) -> Result<std::option::Option<CommandKind>, Unknown> {
			Err(Unknown)
		}

		fn is_path(&mut self, _: &str, _: bool) -> Result<bool, Unknown> {
			Err(Unknown)
		}
	}

	/// The line split into (text, role) runs, whitespace dropped.
	fn runs(line: &str) -> Vec<(String, Role)> {
		runs_at(line, usize::MAX)
	}

	fn runs_at(line: &str, cursor: usize) -> Vec<(String, Role)> {
		let marks = classify(line, cursor, &mut Fake, &[]);
		let mut out: Vec<(String, Role)> = Vec::new();
		let mut prev: std::option::Option<Role> = None;
		for (i, c) in line.char_indices() {
			let role = marks[i].role;
			if c.is_whitespace() && role == Role::Normal {
				prev = None;
				continue;
			}
			match out.last_mut() {
				Some(last) if prev == Some(role) => last.0.push(c),
				_ => out.push((c.to_string(), role)),
			}
			prev = Some(role);
		}
		out
	}

	fn r(pairs: &[(&str, Role)]) -> Vec<(String, Role)> {
		pairs.iter().map(|(s, r)| ((*s).to_owned(), *r)).collect()
	}

	use Role::*;

	#[test]
	fn commands_and_arguments() {
		assert_eq!(
			runs("ls -la --color src"),
			r(&[("ls", Command), ("-la", Option), ("--color", Option), ("src", Param)])
		);
		assert_eq!(runs("nope x"), r(&[("nope", Error), ("x", Param)]));
		assert_eq!(runs("cat -"), r(&[("cat", Command), ("-", Param)]));
		assert_eq!(runs("/bin/sh"), r(&[("/bin/sh", Command)]));
		assert_eq!(runs("ll -h"), r(&[("ll", Function), ("-h", Option)]));
		assert_eq!(
			runs("function f { ls; }"),
			r(&[
				("function", Keyword),
				("f", Function),
				("{", Keyword),
				("ls", Command),
				(";", End),
				("}", Keyword),
			])
		);
	}

	#[test]
	fn separators_start_new_commands() {
		assert_eq!(
			runs("ls | grep x && nope; echo"),
			r(&[
				("ls", Command),
				("|", Redirection),
				("grep", Command),
				("x", Param),
				("&&", End),
				("nope", Error),
				(";", End),
				("echo", Builtin),
			])
		);
	}

	#[test]
	fn quotes_and_expansions() {
		assert_eq!(
			runs(r#"echo "hi $USER" 'x' a\ b $(ls -l)"#),
			r(&[
				("echo", Builtin),
				("\"hi ", Quote),
				("$USER", Variable),
				("\"", Quote),
				("'x'", Quote),
				("a", Param),
				("\\ ", Escape),
				("b", Param),
				("$(", Operator),
				("ls", Command),
				("-l", Option),
				(")", Operator),
			])
		);
		// Unterminated input is fine.
		assert_eq!(runs("echo \"abc"), r(&[("echo", Builtin), ("\"abc", Quote)]));
		assert_eq!(
			runs("echo $(nope"),
			r(&[("echo", Builtin), ("$(", Operator), ("nope", Error)])
		);
	}

	#[test]
	fn quoted_dash_is_not_an_option() {
		assert_eq!(runs("echo '-x'"), r(&[("echo", Builtin), ("'-x'", Quote)]));
	}

	#[test]
	fn keywords() {
		assert_eq!(
			runs("if ls; then echo; fi"),
			r(&[
				("if", Keyword),
				("ls", Command),
				(";", End),
				("then", Keyword),
				("echo", Builtin),
				(";", End),
				("fi", Keyword),
			])
		);
		assert_eq!(
			runs("for f in a b; do cat $f; done"),
			r(&[
				("for", Keyword),
				("f", Variable),
				("in", Keyword),
				("a", Param),
				("b", Param),
				(";", End),
				("do", Keyword),
				("cat", Command),
				("$f", Variable),
				(";", End),
				("done", Keyword),
			])
		);
		// `if` as an argument is just an argument.
		assert_eq!(runs("echo if"), r(&[("echo", Builtin), ("if", Param)]));
	}

	#[test]
	fn case_patterns() {
		assert_eq!(
			runs("case $x in a|b) ls;; esac"),
			r(&[
				("case", Keyword),
				("$x", Variable),
				("in", Keyword),
				("a", Param),
				("|", Operator),
				("b", Param),
				(")", Operator),
				("ls", Command),
				(";;", End),
				("esac", Keyword),
			])
		);
	}

	#[test]
	fn assignments_and_functions() {
		assert_eq!(
			runs("FOO=bar ls"),
			r(&[("FOO", Variable), ("=", Operator), ("bar", Param), ("ls", Command)])
		);
		assert_eq!(
			runs("arr=(a b)"),
			r(&[
				("arr", Variable),
				("=(", Operator),
				("a", Param),
				("b", Param),
				(")", Operator)
			])
		);
		assert_eq!(
			runs("greet() { echo; }"),
			r(&[
				("greet", Function),
				("()", Operator),
				("{", Keyword),
				("echo", Builtin),
				(";", End),
				("}", Keyword),
			])
		);
	}

	#[test]
	fn redirections() {
		assert_eq!(
			runs("ls >out 2>&1 <src"),
			r(&[
				("ls", Command),
				(">out", Redirection),
				("2>&1", Redirection),
				("<src", Redirection),
			])
		);
		assert_eq!(
			runs("cat <<EOF\nhello\nEOF\nls"),
			r(&[
				("cat", Command),
				("<<EOF", Redirection),
				("hello\n", Quote),
				("EOF", Redirection),
				("ls", Command),
			])
		);
	}

	#[test]
	fn wrappers_and_tests() {
		assert_eq!(
			runs("command -v nope"),
			r(&[("command", Builtin), ("-v", Option), ("nope", Error)])
		);
		assert_eq!(
			runs("sudo -u root nope x"),
			r(&[
				("sudo", Command),
				("-u", Option),
				("root", Param),
				("nope", Error),
				("x", Param)
			])
		);
		assert_eq!(
			runs("[[ -f a && -n b ]]"),
			r(&[
				("[[", Keyword),
				("-f", Option),
				("a", Param),
				("&&", Operator),
				("-n", Option),
				("b", Param),
				("]]", Keyword),
			])
		);
	}

	#[test]
	fn comments_and_stray_parens() {
		assert_eq!(runs("ls # hi"), r(&[("ls", Command), ("# hi", Comment)]));
		assert_eq!(runs("ls a#b"), r(&[("ls", Command), ("a#b", Param)]));
		assert_eq!(runs("ls )"), r(&[("ls", Command), (")", Error)]));
		assert_eq!(runs("(ls)"), r(&[("(", Operator), ("ls", Command), (")", Operator)]));
	}

	#[test]
	fn arithmetic() {
		assert_eq!(
			runs("echo $((x + 1))"),
			r(&[
				("echo", Builtin),
				("$((", Operator),
				("x", Variable),
				(" + 1", Param),
				("))", Operator),
			])
		);
	}

	#[test]
	fn valid_paths() {
		let marks = classify("cat Cargo.toml nope", usize::MAX, &mut Fake, &[]);
		assert!(marks[4].valid_path && marks[13].valid_path);
		assert!(!marks[15].valid_path);
		// A prefix only counts while it's being typed.
		assert!(!classify("cat Car", usize::MAX, &mut Fake, &[])[4].valid_path);
		assert!(classify("cat Car", 7, &mut Fake, &[])[4].valid_path);
		// Command names are never underlined.
		assert!(!classify("src", usize::MAX, &mut Fake, &[])[0].valid_path);
	}

	#[test]
	fn unknown_keeps_previous_highlighting() {
		// Typing on after an unknown name: stays red until the answer comes.
		let before = classify("nope", usize::MAX, &mut Fake, &[]);
		assert_eq!(before[0].role, Error);
		assert_eq!(classify("slowx", usize::MAX, &mut Fake, &before)[0].role, Error);
		let before = classify("git", usize::MAX, &mut Fake, &[]);
		assert_eq!(classify("slowx", usize::MAX, &mut Fake, &before)[0].role, Command);
		// Nothing to go by: not red, unless it's a single character.
		assert_eq!(classify("slowx", usize::MAX, &mut Fake, &[])[0].role, Command);
		assert_eq!(classify("s", usize::MAX, &mut FakeSlow, &[])[0].role, Error);

		let before = classify("cat Car", 7, &mut Fake, &[]);
		assert!(classify("cat slowc", 9, &mut Fake, &before)[4].valid_path);
		let before = classify("cat Xyz", 7, &mut Fake, &[]);
		assert!(!classify("cat slowc", 9, &mut Fake, &before)[4].valid_path);
	}

	#[test]
	fn multibyte_text() {
		assert_eq!(
			runs("echo ä€ \"ü\""),
			r(&[("echo", Builtin), ("ä€", Param), ("\"ü\"", Quote)])
		);
		let _ = runs_at("ä", 1);
	}
}
