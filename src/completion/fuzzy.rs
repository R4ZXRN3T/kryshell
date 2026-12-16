//! Fish-style fallback matching, for when nothing starts with what was typed.
//!
//! Like fish, a candidate is ranked by how well it matches (prefix, prefix
//! ignoring case, substring, …, letters in order) and only the best rank found
//! is offered: `lock` finds `Cargo.lock`, `readme` finds `README.md`, `cmpl`
//! finds `completer.rs`. Path components are expanded too, so `s/c/com`
//! finds `src/completion/completer.rs`.

use std::path::{Path, PathBuf};

/// How many candidates a fallback offers at most.
const LIMIT: usize = 200;

/// How well a candidate matches; lower is better.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
	Prefix,
	PrefixIgnoreCase,
	Substring,
	SubstringIgnoreCase,
	/// The typed letters appear in order (ignoring case).
	Subsequence,
}

pub fn rank(candidate: &str, typed: &str) -> Option<Rank> {
	if candidate.starts_with(typed) {
		return Some(Rank::Prefix);
	}
	let lower = candidate.to_lowercase();
	let typed_lower = typed.to_lowercase();
	if lower.starts_with(&typed_lower) {
		Some(Rank::PrefixIgnoreCase)
	} else if candidate.contains(typed) {
		Some(Rank::Substring)
	} else if lower.contains(&typed_lower) {
		Some(Rank::SubstringIgnoreCase)
	} else {
		let mut chars = lower.chars();
		typed_lower
			.chars()
			.all(|t| chars.any(|c| c == t))
			.then_some(Rank::Subsequence)
	}
}

/// Keeps the candidates of the best rank only, in (case-insensitive) alphabetical order.
fn best<T>(mut ranked: Vec<(Rank, String, T)>) -> Vec<(String, T)> {
	let Some(top) = ranked.iter().map(|r| r.0).min() else {
		return Vec::new();
	};
	ranked.retain(|r| r.0 == top);
	ranked.sort_by_cached_key(|r| (r.1.to_lowercase(), r.1.clone()));
	ranked.truncate(LIMIT);
	ranked.into_iter().map(|(_, name, extra)| (name, extra)).collect()
}

/// Command names matching `typed`.
pub fn commands<'a>(names: impl Iterator<Item = &'a str>, typed: &str) -> Vec<String> {
	if typed.is_empty() {
		return Vec::new();
	}
	let ranked = names
		.filter_map(|name| Some((rank(name, typed)?, name.to_owned(), ())))
		.collect();
	let mut names: Vec<String> = best(ranked).into_iter().map(|(n, ())| n).collect();
	names.dedup();
	names
}

/// A path found for the typed word.
#[derive(Debug, PartialEq, Eq)]
pub struct PathMatch {
	/// The whole word, unescaped, with the typed directory part (expanded if
	/// needed) in front; directories end in a separator.
	pub text: String,
	/// The last component, as shown in the menu.
	pub name: String,
	pub is_dir: bool,
}

fn is_sep(c: char) -> bool {
	c == '/' || (cfg!(windows) && c == '\\')
}

/// Paths matching `typed` (unescaped).
pub fn paths(typed: &str, cwd: &Path, home: Option<&Path>, dirs_only: bool) -> Vec<PathMatch> {
	let sep = typed.chars().find(|&c| is_sep(c)).unwrap_or('/');
	let (dir_part, last) = match typed.rfind(is_sep) {
		Some(i) => (&typed[..=i], &typed[i + 1..]),
		None => ("", typed),
	};
	if last.is_empty() && dir_part.is_empty() {
		return Vec::new();
	}

	let mut ranked = Vec::new();
	for (dir_text, dir) in expand_dirs(dir_part, sep, cwd, home) {
		let Ok(entries) = std::fs::read_dir(&dir) else { continue };
		for entry in entries.flatten() {
			let Ok(name) = entry.file_name().into_string() else {
				continue;
			};
			if name.starts_with('.') && !last.starts_with('.') {
				continue;
			}
			let is_dir = entry.path().is_dir();
			if dirs_only && !is_dir {
				continue;
			}
			let Some(rank) = (if last.is_empty() {
				Some(Rank::Prefix)
			} else {
				rank(&name, last)
			}) else {
				continue;
			};
			let mut text = format!("{dir_text}{name}");
			if is_dir {
				text.push(sep);
			}
			ranked.push((rank, text, (name, is_dir)));
		}
	}
	best(ranked)
		.into_iter()
		.map(|(text, (name, is_dir))| PathMatch { text, name, is_dir })
		.collect()
}

/// The directories `dir_part` (ending in a separator, or empty) may stand
/// for, as (text to show, real path). A component that doesn't exist is
/// matched against the directory's subdirectories by prefix, ignoring case.
fn expand_dirs(dir_part: &str, sep: char, cwd: &Path, home: Option<&Path>) -> Vec<(String, PathBuf)> {
	let (root_text, root, rest) = split_root(dir_part, cwd, home);
	let Some(root) = root else { return Vec::new() };
	let mut dirs = vec![(root_text.to_owned(), root)];
	for component in rest.split(is_sep).filter(|c| !c.is_empty()) {
		let mut next = Vec::new();
		for (text, path) in &dirs {
			let exact = path.join(component);
			if matches!(component, "." | "..") || exact.is_dir() {
				next.push((format!("{text}{component}{sep}"), exact));
				continue;
			}
			let Ok(entries) = std::fs::read_dir(path) else { continue };
			let lower = component.to_lowercase();
			for entry in entries.flatten() {
				let Ok(name) = entry.file_name().into_string() else {
					continue;
				};
				if name.to_lowercase().starts_with(&lower) && entry.path().is_dir() {
					next.push((format!("{text}{name}{sep}"), entry.path()));
				}
			}
		}
		next.truncate(LIMIT);
		dirs = next;
	}
	dirs
}

/// Splits off where a path starts: `/`, `~/`, a drive (`C:/`), or the working directory.
fn split_root<'a>(dir_part: &'a str, cwd: &Path, home: Option<&Path>) -> (&'a str, Option<PathBuf>, &'a str) {
	if let Some(rest) = dir_part.strip_prefix('~')
		&& (rest.is_empty() || rest.starts_with(is_sep))
	{
		return (&dir_part[..1], home.map(Path::to_path_buf), rest);
	}
	if dir_part.starts_with(is_sep) {
		return (&dir_part[..1], Some(PathBuf::from(&dir_part[..1])), &dir_part[1..]);
	}
	let bytes = dir_part.as_bytes();
	if cfg!(windows)
		&& bytes.len() >= 3
		&& bytes[0].is_ascii_alphabetic()
		&& bytes[1] == b':'
		&& is_sep(bytes[2] as char)
	{
		return (&dir_part[..3], Some(PathBuf::from(&dir_part[..3])), &dir_part[3..]);
	}
	("", Some(cwd.to_path_buf()), dir_part)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn ranks() {
		assert_eq!(rank("cargo", "car"), Some(Rank::Prefix));
		assert_eq!(rank("README.md", "read"), Some(Rank::PrefixIgnoreCase));
		assert_eq!(rank("Cargo.lock", "lock"), Some(Rank::Substring));
		assert_eq!(rank("Cargo.lock", "LOCK"), Some(Rank::SubstringIgnoreCase));
		assert_eq!(rank("completer.rs", "cmpl"), Some(Rank::Subsequence));
		assert_eq!(rank("completer.rs", "xyz"), None);
	}

	#[test]
	fn keeps_best_rank_only() {
		let names = ["cargo", "Cargo.toml", "scarf"];
		assert_eq!(commands(names.into_iter(), "car"), ["cargo"]);
		assert_eq!(commands(names.into_iter(), "CAR"), ["cargo", "Cargo.toml"]);
		assert_eq!(commands(names.into_iter(), "arf"), ["scarf"]);
	}

	#[test]
	fn finds_paths() {
		let tmp = std::env::temp_dir().join(format!("krsh-fuzzy-{}", std::process::id()));
		std::fs::create_dir_all(tmp.join("src/completion")).unwrap();
		std::fs::write(tmp.join("src/completion/completer.rs"), "").unwrap();
		std::fs::write(tmp.join("src/completion/hinter.rs"), "").unwrap();
		std::fs::write(tmp.join("Cargo.lock"), "").unwrap();
		std::fs::write(tmp.join("README.md"), "").unwrap();

		let texts = |typed: &str, dirs_only: bool| -> Vec<String> {
			paths(typed, &tmp, None, dirs_only)
				.into_iter()
				.map(|m| m.text)
				.collect()
		};
		assert_eq!(texts("lock", false), ["Cargo.lock"]);
		assert_eq!(texts("readme", false), ["README.md"]);
		assert_eq!(texts("s/c/com", false), ["src/completion/completer.rs"]);
		assert_eq!(
			texts("s/c/", false),
			["src/completion/completer.rs", "src/completion/hinter.rs"]
		);
		assert_eq!(texts("SR", true), ["src/"]);
		assert_eq!(texts("src/cmpl/", false), Vec::<String>::new());
		assert_eq!(texts("rdm", false), ["README.md"]);

		std::fs::remove_dir_all(&tmp).unwrap();
	}
}
