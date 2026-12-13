//! Paste detection for terminals without bracketed paste.
//!
//! On Windows, crossterm reads the console API, which has no bracketed paste:
//! a paste arrives as ordinary key presses, and every pasted newline would be an
//! Enter that runs the command. This detector notices that the keys arrive
//! faster than anyone can type, so reedline puts the whole paste into the
//! buffer as one (possibly multi-line) command instead, like fish does.

use reedline::PasteBurstHook;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Keys closer together than this came from a paste, not from typing (auto-repeat
/// is ~30 ms apart).
const MACHINE_GAP: Duration = Duration::from_millis(10);

/// This many chars in a row, each within `MACHINE_GAP` of the previous, make a paste.
const BURST_CHARS: u32 = 2;

/// A paste is over when no key arrived for this long.
const IDLE: Duration = Duration::from_millis(30);

#[derive(Default)]
pub struct PasteDetector {
	state: Mutex<State>,
}

#[derive(Default)]
struct State {
	last_char: Option<Instant>,
	/// Chars in the current run of machine-speed input.
	run: u32,
	/// Latched until `settle`, as reedline requires.
	burst: bool,
}

impl PasteDetector {
	fn state(&self) -> std::sync::MutexGuard<'_, State> {
		self.state.lock().unwrap_or_else(|e| e.into_inner())
	}
}

impl PasteBurstHook for PasteDetector {
	fn on_char(&self, _c: char) {
		let mut s = self.state();
		let now = Instant::now();
		let fast = s.last_char.is_some_and(|t| now.duration_since(t) < MACHINE_GAP);
		s.run = if fast { s.run + 1 } else { 1 };
		s.last_char = Some(now);
		if s.run >= BURST_CHARS {
			s.burst = true;
		}
	}

	fn enter_is_newline(&self) -> bool {
		// Only asked outside a detected burst: an Enter right after a char
		// (e.g. the newline in a pasted `a\nb`) is part of the paste.
		self.state().last_char.is_some_and(|t| t.elapsed() < MACHINE_GAP)
	}

	fn is_burst_active(&self) -> bool {
		self.state().burst
	}

	fn poll_timeout(&self) -> Duration {
		IDLE
	}

	fn settle(&self) {
		*self.state() = State::default();
	}

	fn resolve_burst(&self, text: &str) -> Option<String> {
		// A copied line usually ends with a newline; keep it in the editor
		// instead of leaving an empty last line. The user still presses Enter.
		Some(text.trim_end_matches(['\n', '\r']).to_owned())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn fast_chars_are_a_burst() {
		let d = PasteDetector::default();
		d.on_char('a');
		assert!(!d.is_burst_active());
		d.on_char('b');
		assert!(d.is_burst_active());
		assert!(d.enter_is_newline());
		d.settle();
		assert!(!d.is_burst_active());
		assert!(!d.enter_is_newline());
	}

	#[test]
	fn typing_is_not_a_burst() {
		let d = PasteDetector::default();
		d.on_char('a');
		std::thread::sleep(MACHINE_GAP * 2);
		d.on_char('b');
		assert!(!d.is_burst_active());
		std::thread::sleep(MACHINE_GAP * 2);
		assert!(!d.enter_is_newline());
	}

	#[test]
	fn trailing_newline_is_dropped() {
		let d = PasteDetector::default();
		assert_eq!(d.resolve_burst("ls\npwd\n").as_deref(), Some("ls\npwd"));
	}
}
