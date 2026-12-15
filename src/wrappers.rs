//! Commands that run another command: `sudo ls`, `time make`, `env A=1 cargo run`.
//!
//! Tab completion and highlighting look through them, so the wrapped command is
//! completed and colored like a command of its own.

/// How a wrapper's arguments look before the wrapped command.
struct Spec {
	names: &'static [&'static str],
	/// Options whose value is the next word (`sudo -u root`).
	options_with_value: &'static [&'static str],
	/// Arguments before the command that aren't options (`timeout 5s cmd`).
	positionals: u8,
	/// Accepts `NAME=value` words before the command (`env`).
	assignments: bool,
}

const SPECS: &[Spec] = &[
	Spec {
		names: &["sudo"],
		options_with_value: &[
			"-u",
			"-g",
			"-C",
			"-D",
			"-p",
			"-r",
			"-t",
			"-U",
			"-T",
			"-R",
			"--user",
			"--group",
			"--close-from",
			"--chdir",
			"--prompt",
			"--role",
			"--type",
			"--other-user",
			"--command-timeout",
			"--chroot",
		],
		positionals: 0,
		assignments: true,
	},
	Spec {
		names: &["doas"],
		options_with_value: &["-u", "-C"],
		positionals: 0,
		assignments: false,
	},
	Spec {
		names: &["run0"],
		options_with_value: &[
			"-u",
			"-g",
			"-D",
			"--user",
			"--group",
			"--chdir",
			"--nice",
			"--setenv",
			"--property",
			"--unit",
			"--description",
			"--slice",
			"--background",
		],
		positionals: 0,
		assignments: false,
	},
	Spec {
		names: &["pkexec"],
		options_with_value: &["--user"],
		positionals: 0,
		assignments: false,
	},
	Spec {
		names: &["time"],
		options_with_value: &["-f", "-o", "--format", "--output"],
		positionals: 0,
		assignments: false,
	},
	Spec {
		names: &["nice"],
		options_with_value: &["-n", "--adjustment"],
		positionals: 0,
		assignments: false,
	},
	Spec {
		names: &["ionice"],
		options_with_value: &["-c", "-n", "--class", "--classdata"],
		positionals: 0,
		assignments: false,
	},
	Spec {
		names: &["env"],
		options_with_value: &["-u", "-C", "-S", "--unset", "--chdir", "--split-string"],
		positionals: 0,
		assignments: true,
	},
	Spec {
		names: &["timeout"],
		options_with_value: &["-s", "-k", "--signal", "--kill-after"],
		positionals: 1,
		assignments: false,
	},
	Spec {
		names: &["watch"],
		options_with_value: &["-n", "-q", "--interval", "--equexit"],
		positionals: 0,
		assignments: false,
	},
	Spec {
		names: &["stdbuf"],
		options_with_value: &["-i", "-o", "-e", "--input", "--output", "--error"],
		positionals: 0,
		assignments: false,
	},
	Spec {
		names: &["strace", "ltrace"],
		options_with_value: &["-e", "-o", "-p", "-s", "-u", "-a", "-E", "-P", "-I", "-X", "-b"],
		positionals: 0,
		assignments: false,
	},
	Spec {
		names: &["xargs"],
		options_with_value: &[
			"-a",
			"-d",
			"-E",
			"-I",
			"-L",
			"-n",
			"-P",
			"-s",
			"--arg-file",
			"--delimiter",
			"--max-args",
		],
		positionals: 0,
		assignments: false,
	},
	Spec {
		names: &["nohup", "command", "builtin", "unbuffer", "chronic", "caffeinate"],
		options_with_value: &[],
		positionals: 0,
		assignments: false,
	},
	Spec {
		names: &["exec"],
		options_with_value: &["-a"],
		positionals: 0,
		assignments: false,
	},
];

/// What a word after a wrapper is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arg {
	/// One of the wrapper's options (`-u`).
	Option,
	/// An option's value, a positional argument or an assignment.
	Value,
	/// The wrapped command's name.
	Command,
}

/// Reads the arguments of a wrapper up to the wrapped command.
#[derive(Clone, Debug)]
pub struct Args {
	spec: &'static Spec,
	expect_value: bool,
	positionals: u8,
	options_done: bool,
}

impl std::fmt::Debug for Spec {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(self.names[0])
	}
}

impl Args {
	/// Starts reading after `name` (a command name, possibly a path like
	/// `/usr/bin/time`), if it is a wrapper.
	pub fn start(name: &str) -> Option<Args> {
		let name = name.rsplit('/').next().unwrap_or(name);
		let spec = SPECS.iter().find(|s| s.names.contains(&name))?;
		Some(Args {
			spec,
			expect_value: false,
			positionals: spec.positionals,
			options_done: false,
		})
	}

	/// Classifies the next word (with quotes removed).
	pub fn next(&mut self, word: &str) -> Arg {
		if std::mem::take(&mut self.expect_value) {
			return Arg::Value;
		}
		if !self.options_done && word.starts_with('-') && word != "-" {
			if word == "--" {
				self.options_done = true;
			} else {
				self.expect_value = self.spec.options_with_value.contains(&word);
			}
			return Arg::Option;
		}
		if self.spec.assignments && is_assignment(word) {
			return Arg::Value;
		}
		if self.positionals > 0 {
			self.positionals -= 1;
			return Arg::Value;
		}
		Arg::Command
	}
}

/// `NAME=value`.
pub fn is_assignment(word: &str) -> bool {
	let Some((name, _)) = word.split_once('=') else {
		return false;
	};
	let mut chars = name.chars();
	chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
		&& chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
	use super::*;

	fn classify(words: &[&str]) -> Vec<Arg> {
		let mut args = Args::start(words[0]).expect("a wrapper");
		words[1..].iter().map(|w| args.next(w)).collect()
	}

	#[test]
	fn finds_the_wrapped_command() {
		use Arg::*;
		assert_eq!(classify(&["sudo", "ls"]), [Command]);
		assert_eq!(classify(&["sudo", "-u", "root", "ls"]), [Option, Value, Command]);
		assert_eq!(classify(&["sudo", "-uroot", "-E", "ls"]), [Option, Option, Command]);
		assert_eq!(classify(&["/usr/bin/time", "-v", "make"]), [Option, Command]);
		assert_eq!(classify(&["env", "-i", "A=1", "cargo"]), [Option, Value, Command]);
		assert_eq!(
			classify(&["timeout", "-s", "KILL", "5", "sleep"]),
			[Option, Value, Value, Command]
		);
		assert_eq!(classify(&["nice", "--", "-x"]), [Option, Command]);
		assert!(Args::start("ls").is_none());
	}
}
