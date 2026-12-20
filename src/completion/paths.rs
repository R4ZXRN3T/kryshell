//! Path suggestions for the word under the cursor.

use super::words::{LastWord, escape};
use crate::fscache::FsCache;
use std::path::{Path, PathBuf};

fn is_sep(c: char) -> bool {
	c == '/' || (cfg!(windows) && c == '\\')
}

fn looks_like_path(s: &str) -> bool {
	s.starts_with(['.', '~']) || s.contains(is_sep)
}

/// The text to append to complete `word` to an existing path, or `None`.
///
/// Like fish, it picks the first match in (case-insensitive) alphabetical order;
/// directories get a trailing separator. Hidden entries are only suggested once a
/// `.` has been typed. Command names are only completed as paths if they look
/// like one (`./x`, `~/x`, `dir/x`). `None` too while the directory is still
/// being read (see [`crate::fscache`]).
pub fn suggest(word: &LastWord, cwd: &Path, home: Option<&Path>, fs: &FsCache) -> Option<String> {
	let typed = word.unescaped.as_str();
	if word.is_command_position && !looks_like_path(typed) {
		return None;
	}

	let (dir_part, prefix, sep) = match typed.rfind(is_sep) {
		Some(i) => (&typed[..=i], &typed[i + 1..], &typed[i..=i]),
		None => ("", typed, "/"),
	};
	let dir = resolve_dir(dir_part, cwd, home)?;

	let entries = fs.list(&dir)?;
	let mut best: Option<(&str, bool)> = None;
	for entry in entries.iter() {
		let (name, is_dir) = (entry.name.as_str(), entry.is_dir);
		if !name.starts_with(prefix) || (name.starts_with('.') && !prefix.starts_with('.')) {
			continue;
		}
		if name.len() == prefix.len() && !is_dir {
			continue; // already complete
		}
		let better = match &best {
			None => true,
			Some((current, _)) => sort_key(name) < sort_key(current),
		};
		if better {
			best = Some((name, is_dir));
		}
	}

	let (name, is_dir) = best?;
	if is_dir {
		// Read ahead: it's likely typed into next.
		let _ = fs.list(&dir.join(name));
	}
	let mut rest = escape(&name[prefix.len()..]);
	if is_dir {
		rest.push_str(sep);
	}
	(!rest.is_empty()).then_some(rest)
}

fn sort_key(name: &str) -> (String, &str) {
	(name.to_lowercase(), name)
}

/// Turns the typed directory part into a real directory.
fn resolve_dir(dir_part: &str, cwd: &Path, home: Option<&Path>) -> Option<PathBuf> {
	if dir_part.is_empty() {
		return Some(cwd.to_path_buf());
	}
	if let Some(rest) = dir_part.strip_prefix('~') {
		// Only `~/…`; `~user/…` is not supported.
		if !rest.starts_with(is_sep) {
			return None;
		}
		return Some(home?.join(rest.trim_start_matches(is_sep)));
	}
	Some(cwd.join(dir_part))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::completion::words::last_word;

	fn suggest_in(dir: &Path, line: &str) -> Option<String> {
		suggest(&last_word(line)?, dir, None, &FsCache::blocking())
	}

	#[test]
	fn suggests_paths() {
		let tmp = std::env::temp_dir().join(format!("krsh-paths-{}", std::process::id()));
		std::fs::create_dir_all(tmp.join("src dir")).unwrap();
		std::fs::create_dir_all(tmp.join("Docs")).unwrap();
		std::fs::write(tmp.join("readme.md"), "").unwrap();
		std::fs::write(tmp.join("rebuild.sh"), "").unwrap();
		std::fs::write(tmp.join(".hidden"), "").unwrap();

		assert_eq!(suggest_in(&tmp, "cat rea").as_deref(), Some("dme.md"));
		assert_eq!(suggest_in(&tmp, "cat re").as_deref(), Some("adme.md")); // alphabetical
		assert_eq!(suggest_in(&tmp, "cd sr").as_deref(), Some("c\\ dir/"));
		assert_eq!(suggest_in(&tmp, "cd Docs").as_deref(), Some("/"));
		assert_eq!(suggest_in(&tmp, "cat readme.md"), None);
		assert_eq!(suggest_in(&tmp, "cat .h").as_deref(), Some("idden"));
		assert_eq!(suggest_in(&tmp, "cat h"), None); // hidden needs a dot
		assert_eq!(suggest_in(&tmp, "rea"), None); // command position
		assert_eq!(suggest_in(&tmp, "./reb").as_deref(), Some("uild.sh"));

		std::fs::remove_dir_all(&tmp).unwrap();
	}
}
