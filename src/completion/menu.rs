//! Fish-style Tab completion menu.
//!
//! The first Tab puts the first completion straight into the line, and every
//! further Tab swaps in the next one. The inserted text gets a background (see
//! [`PreviewRange`]). Typing or Enter keeps the completion; Esc closes the
//! menu and puts back what was typed.
//!
//! [`PreviewMenu`] wraps reedline's [`ColumnarMenu`] for the drawing and the
//! navigation; the menu itself works on the line as typed, while the editor
//! shows the line with the selected completion in it.
//!
//! The shown completion has no trailing space, so a typed space confirms it;
//! Enter adds the space like accepting any completion does.
//!
//! reedline lays out the line before a menu handles its events (a Tab moves
//! the selection only while painting), so a changed line would only appear
//! with the next key. The menu asks for one more paint instead (see
//! [`RepaintSlot`]).

use reedline::{
	ColumnarMenu, Completer, Editor, LineBuffer, Menu, MenuEvent, MenuSettings, Painter, RepaintSignal, Suggestion,
	UndoBehavior,
};
use std::cell::Cell;
use std::ops::Range;
use std::sync::{Arc, Mutex, OnceLock};

/// The bytes of the line the shown completion inserted, for the highlighter.
pub type PreviewRange = Arc<Mutex<Option<Range<usize>>>>;

/// The editor's [`RepaintSignal`], filled in once the editor exists (the menu
/// is built before it).
pub type RepaintSlot = Arc<OnceLock<RepaintSignal>>;

pub struct PreviewMenu {
	inner: ColumnarMenu,
	/// The line as typed (and cursor), while a completion is shown in its place.
	original: Option<(String, usize)>,
	/// The line with the completion in it, as last written to the editor.
	preview: Option<String>,
	/// The menu was closed; the next paint decides whether to put back
	/// `original` (Esc) or keep what's on the line (an edit).
	closing: bool,
	/// The completion was accepted (Enter, or a lone match).
	accepted: Cell<bool>,
	range: PreviewRange,
	repaint: RepaintSlot,
}

impl PreviewMenu {
	pub fn new(inner: ColumnarMenu, range: PreviewRange, repaint: RepaintSlot) -> Self {
		Self {
			inner,
			original: None,
			preview: None,
			closing: false,
			accepted: Cell::new(false),
			range,
			repaint,
		}
	}

	/// Paints again right away: the line changed after it was laid out.
	fn request_repaint(&self) {
		if let Some(signal) = self.repaint.get() {
			signal.request_repaint();
		}
	}

	fn reset(&mut self) {
		self.original = None;
		self.preview = None;
		self.closing = false;
		self.accepted.set(false);
		self.set_range(None);
	}

	fn set_range(&self, range: Option<Range<usize>>) {
		if let Ok(mut current) = self.range.lock() {
			*current = range;
		}
	}

	/// Whether the editor still shows the completion we put there.
	fn showing_preview(&self, editor: &Editor) -> bool {
		self.preview.as_deref() == Some(editor.get_buffer())
	}

	/// Puts the line as typed back into the editor.
	fn restore(&self, editor: &mut Editor) {
		if let Some((line, cursor)) = &self.original {
			set_line(editor, line, *cursor);
		}
	}

	/// Runs `f` with the line as typed in the editor (so the menu sees what
	/// was typed, not the completion), then shows the selection again.
	fn on_original<R>(&mut self, editor: &mut Editor, f: impl FnOnce(&mut ColumnarMenu, &mut Editor) -> R) -> R {
		let before = editor.get_buffer().to_owned();
		if self.showing_preview(editor) {
			self.restore(editor);
		} else {
			// Nothing of ours on the line: this is what was typed.
			self.preview = None;
			self.original = Some((editor.get_buffer().to_owned(), cursor(editor)));
		}
		let result = f(&mut self.inner, editor);
		self.show_selection(editor);
		if editor.get_buffer() != before {
			self.request_repaint();
		}
		result
	}

	/// Completes a close: Esc leaves our completion on the line (so the line as
	/// typed comes back), an edit would have changed it (so it stays).
	fn finish_closing(&mut self, editor: &mut Editor) {
		if self.showing_preview(editor) {
			self.restore(editor);
			self.request_repaint();
		}
		self.reset();
	}

	/// Writes the selected completion into the line (which holds the line as typed).
	fn show_selection(&mut self, editor: &mut Editor) {
		let Some((original, _)) = &self.original else { return };
		if !self.inner.is_visible() || self.inner.get_values().is_empty() {
			self.preview = None;
			self.set_range(None);
			return;
		}
		self.inner.replace_in_buffer(editor);
		// Without the space accepting would add, so a typed space confirms.
		let mut shown = editor.get_buffer().to_owned();
		let end = cursor(editor);
		if shown[..end].ends_with(' ') && !shown[..end - 1].ends_with('\\') && !original[..].ends_with(' ') {
			shown.remove(end - 1);
			set_line(editor, &shown, end - 1);
		}
		self.set_range(changed_range(original, &shown));
		self.preview = Some(shown);
	}
}

impl Menu for PreviewMenu {
	fn settings(&self) -> &MenuSettings {
		self.inner.settings()
	}

	fn is_active(&self) -> bool {
		self.inner.is_active() || self.closing
	}

	fn set_active(&mut self, active: bool) {
		self.inner.set_active(active);
	}

	fn clear_input(&mut self) {
		self.inner.clear_input();
	}

	fn menu_event(&mut self, event: MenuEvent) {
		match event {
			MenuEvent::Activate(_) => {
				self.reset();
				self.inner.menu_event(event);
			}
			MenuEvent::Deactivate => {
				// The editor is needed to put the line back; it comes with the
				// next paint, which a closing menu stays active for.
				self.closing = self.preview.is_some() && !self.accepted.get();
				if !self.closing {
					self.reset();
				}
				self.inner.menu_event(event);
			}
			// Typing keeps the completion and goes on from there.
			MenuEvent::Edit(_) => {
				self.reset();
				self.inner.menu_event(MenuEvent::Deactivate);
			}
			event => self.inner.menu_event(event),
		}
	}

	fn can_quick_complete(&self) -> bool {
		self.inner.can_quick_complete()
	}

	fn can_partially_complete(
		&mut self,
		values_updated: bool,
		editor: &mut Editor,
		completer: &mut dyn Completer,
	) -> bool {
		self.on_original(editor, |inner, editor| {
			inner.can_partially_complete(values_updated, editor, completer)
		})
	}

	fn update_values(&mut self, editor: &mut Editor, completer: &mut dyn Completer) {
		if self.closing || !self.inner.is_active() {
			return self.inner.update_values(editor, completer);
		}
		self.on_original(editor, |inner, editor| inner.update_values(editor, completer));
	}

	fn reset_position(&mut self) {
		self.inner.reset_position();
	}

	fn update_working_details(&mut self, editor: &mut Editor, completer: &mut dyn Completer, painter: &Painter) {
		if self.closing {
			return self.finish_closing(editor);
		}
		self.on_original(editor, |inner, editor| {
			inner.update_working_details(editor, completer, painter);
		});
	}

	fn replace_in_buffer(&self, editor: &mut Editor) {
		if self.showing_preview(editor) {
			self.restore(editor);
		}
		self.inner.replace_in_buffer(editor);
		self.accepted.set(true);
		self.set_range(None);
	}

	fn menu_required_lines(&self, terminal_columns: u16) -> u16 {
		if self.closing {
			0
		} else {
			self.inner.menu_required_lines(terminal_columns)
		}
	}

	fn menu_string(&self, available_lines: u16, use_ansi_coloring: bool) -> String {
		if self.closing {
			String::new()
		} else {
			self.inner.menu_string(available_lines, use_ansi_coloring)
		}
	}

	fn min_rows(&self) -> u16 {
		if self.closing { 0 } else { self.inner.min_rows() }
	}

	fn get_values(&self) -> &[Suggestion] {
		if self.closing { &[] } else { self.inner.get_values() }
	}

	fn results_are_provisional(&self) -> bool {
		self.inner.results_are_provisional()
	}

	fn is_awaiting_first_answer(&self) -> bool {
		self.inner.is_awaiting_first_answer()
	}

	fn is_visible(&self) -> bool {
		!self.closing && self.inner.is_visible()
	}

	fn set_cursor_pos(&mut self, pos: (u16, u16)) {
		self.inner.set_cursor_pos(pos);
	}
}

fn cursor(editor: &mut Editor) -> usize {
	let mut pos = 0;
	editor.edit_buffer(|buffer| pos = buffer.insertion_point(), UndoBehavior::NoOp);
	pos
}

/// Replaces the line without leaving an undo step per shown completion.
fn set_line(editor: &mut Editor, line: &str, cursor: usize) {
	editor.edit_buffer(
		|buffer: &mut LineBuffer| {
			buffer.set_buffer(line.to_owned());
			buffer.set_insertion_point(cursor.min(line.len()));
		},
		UndoBehavior::NoOp,
	);
}

/// The part of `after` that differs from `before` (trailing whitespace left out).
fn changed_range(before: &str, after: &str) -> Option<Range<usize>> {
	let prefix = before
		.char_indices()
		.zip(after.chars())
		.find(|((_, a), b)| a != b)
		.map_or(before.len().min(after.len()), |((i, _), _)| i);
	let suffix = before[prefix..]
		.chars()
		.rev()
		.zip(after[prefix..].chars().rev())
		.take_while(|(a, b)| a == b)
		.map(|(a, _)| a.len_utf8())
		.sum::<usize>();
	let end = after.len() - suffix;
	let end = prefix + after[prefix..end].trim_end().len();
	(end > prefix).then_some(prefix..end)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn changed_ranges() {
		assert_eq!(changed_range("ca", "cat "), Some(2..3));
		assert_eq!(changed_range("cat lock", "cat Cargo.lock "), Some(4..14));
		assert_eq!(changed_range("ls sr | wc", "ls src/ | wc"), Some(5..7));
		assert_eq!(changed_range("ls", "ls"), None);
		assert_eq!(changed_range("ä", "äö "), Some(2..4));
	}

	struct Fake(Vec<&'static str>);

	impl Completer for Fake {
		fn complete(&mut self, line: &str, pos: usize) -> reedline::CompletionResult {
			let start = line[..pos].rfind(' ').map_or(0, |i| i + 1);
			let word = &line[start..pos];
			let values: Vec<Suggestion> = self
				.0
				.iter()
				.filter(|v| v.starts_with(word))
				.map(|v| Suggestion {
					value: (*v).to_owned(),
					span: reedline::Span { start, end: pos },
					append_whitespace: true,
					..Default::default()
				})
				.collect();
			reedline::CompletionResult::fresh(values)
		}
	}

	fn typed(text: &str) -> Editor {
		let mut editor = Editor::default();
		set_line(&mut editor, text, text.len());
		editor
	}

	/// What the engine does on Tab with the menu closed.
	fn tab(menu: &mut PreviewMenu, editor: &mut Editor, completer: &mut Fake) {
		menu.menu_event(MenuEvent::Activate(true));
		menu.update_values(editor, completer);
	}

	fn shown(range: &PreviewRange) -> Option<Range<usize>> {
		range.lock().unwrap().clone()
	}

	#[test]
	fn tab_shows_first_and_esc_restores() {
		let range = PreviewRange::default();
		let mut menu = PreviewMenu::new(ColumnarMenu::default(), range.clone(), RepaintSlot::default());
		let mut completer = Fake(vec!["cargo", "cat"]);
		let mut editor = typed("ca");

		tab(&mut menu, &mut editor, &mut completer);
		assert_eq!(editor.get_buffer(), "cargo");
		assert_eq!(cursor(&mut editor), 5);
		assert_eq!(shown(&range), Some(2..5));
		// Further updates still complete what was typed, not the shown completion.
		menu.update_values(&mut editor, &mut completer);
		assert_eq!(menu.get_values().len(), 2);
		assert_eq!(editor.get_buffer(), "cargo");

		// Esc: closed now, the line comes back with the next paint.
		menu.menu_event(MenuEvent::Deactivate);
		assert!(menu.is_active() && !menu.is_visible());
		menu.finish_closing(&mut editor);
		assert_eq!(editor.get_buffer(), "ca");
		assert_eq!(cursor(&mut editor), 2);
		assert!(!menu.is_active());
		assert_eq!(shown(&range), None);
	}

	#[test]
	fn typing_and_enter_keep_the_completion() {
		let range = PreviewRange::default();
		let mut menu = PreviewMenu::new(ColumnarMenu::default(), range.clone(), RepaintSlot::default());
		let mut completer = Fake(vec!["cargo", "cat"]);

		// Typing: the engine edits the line, then tells the menu.
		let mut editor = typed("ca");
		tab(&mut menu, &mut editor, &mut completer);
		set_line(&mut editor, "cargo ", 6);
		menu.menu_event(MenuEvent::Edit(true));
		assert!(!menu.is_active());
		assert_eq!(editor.get_buffer(), "cargo ");
		assert_eq!(shown(&range), None);

		// Backspace closes the menu instead.
		let mut editor = typed("ca");
		tab(&mut menu, &mut editor, &mut completer);
		set_line(&mut editor, "carg", 4);
		menu.menu_event(MenuEvent::Deactivate);
		menu.finish_closing(&mut editor);
		assert_eq!(editor.get_buffer(), "carg");

		// Enter accepts.
		let mut editor = typed("ca");
		tab(&mut menu, &mut editor, &mut completer);
		menu.replace_in_buffer(&mut editor);
		menu.menu_event(MenuEvent::Deactivate);
		assert!(!menu.is_active());
		assert_eq!(editor.get_buffer(), "cargo ");
	}
}
