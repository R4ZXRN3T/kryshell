//! Unix utilities from multi-call binaries.
//!
//! Every applet of Microsoft's Coreutils for Windows (`coreutils.exe`) and of
//! BusyBox is registered as a small builtin that runs `<binary> <applet> args…`.
//! Because brush resolves commands as *function → builtin → PATH*, and real
//! bash builtins are never replaced, the effective lookup order is:
//!
//! 1. shell function
//! 2. bash builtin (`echo`, `printf`, `test`, `pwd`, …)
//! 3. coreutils applet
//! 4. busybox applet
//! 5. PATH
//!
//! Configuration (read from the shell's own variables, so `export` takes effect
//! at the next prompt; changing PATH also triggers a new search):
//!
//! | variable             | value                                              |
//! |----------------------|----------------------------------------------------|
//! | `KRYSHELL_COREUTILS` | `0`/`off` = disabled, `1`/`on` = locate, or a path |
//! | `KRYSHELL_BUSYBOX`   | same                                               |
//!
//! Both are on by default on Windows and off elsewhere.

use brush_core::builtins::{self, ContentOptions, ContentType, Invocation, ParseArgs, UsageError};
use brush_core::commands::{CommandArg, ShellForCommand, SimpleCommand};
use brush_core::{ExecutionContext, ExecutionResult, Shell, ShellExtensions};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const COREUTILS_VAR: &str = "KRYSHELL_COREUTILS";
const BUSYBOX_VAR: &str = "KRYSHELL_BUSYBOX";
const DEFAULT_ENABLED: bool = cfg!(windows);

/// One source of utilities, in priority order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Provider {
	Coreutils,
	Busybox,
}

impl Provider {
	const ALL: [Provider; 2] = [Provider::Coreutils, Provider::Busybox];

	fn var(self) -> &'static str {
		match self {
			Provider::Coreutils => COREUTILS_VAR,
			Provider::Busybox => BUSYBOX_VAR,
		}
	}

	/// Executable names to look for on PATH.
	fn binary_names(self) -> &'static [&'static str] {
		match self {
			Provider::Coreutils => &["coreutils"],
			Provider::Busybox => &["busybox", "busybox64"],
		}
	}

	/// Well-known install locations outside of PATH.
	fn known_locations(self) -> Vec<PathBuf> {
		let mut out = Vec::new();
		if cfg!(windows) && self == Provider::Coreutils {
			// The installer only puts `<dir>\bin` (per-utility hard links) on PATH.
			for var in ["ProgramFiles", "ProgramW6432"] {
				if let Some(dir) = std::env::var_os(var) {
					out.push(PathBuf::from(dir).join("coreutils").join("coreutils.exe"));
				}
			}
		}
		out
	}
}

/// What a provider resolved to.
#[derive(Clone, Debug)]
struct Resolved {
	binary: PathBuf,
	applets: Vec<String>,
}

/// Everything registration depends on: both variables, and PATH (searched to
/// locate the binaries).
#[derive(Clone, PartialEq, Eq)]
struct Settings {
	vars: [Option<String>; 2],
	path: String,
}

/// Per-shell state, kept in brush's builtin state store.
#[derive(Clone, Default)]
pub struct UtilState {
	/// Inputs the current registration was computed from.
	settings: Option<Settings>,
	/// Applet name → binary that runs it.
	applets: HashMap<String, (Provider, PathBuf)>,
	/// Every name this module ever registered (so we never touch real builtins).
	ours: HashSet<String>,
	/// `--list` output per binary, so toggling a variable doesn't respawn it.
	list_cache: HashMap<PathBuf, Vec<String>>,
}

impl UtilState {
	/// Which binary would run `name`, if any.
	pub fn lookup(&self, name: &str) -> Option<(Provider, &Path)> {
		self.applets.get(name).map(|(p, b)| (*p, b.as_path()))
	}

	/// Whether the builtin `name` (if enabled) is one of the shims registered here.
	pub fn is_shim(&self, name: &str) -> bool {
		self.ours.contains(name)
	}
}

/// Re-reads the configuration variables and PATH, and (re-)registers shims if
/// either changed. Cheap when nothing changed; call it before every prompt.
pub fn sync<SE: ShellExtensions>(shell: &mut Shell<SE>) {
	let settings = Settings {
		vars: Provider::ALL.map(|p| shell.env_str(p.var()).map(|v| v.into_owned())),
		path: shell.env_str("PATH").map(|v| v.into_owned()).unwrap_or_default(),
	};
	let current = shell.builtin_state::<UtilState>();
	if current.and_then(|s| s.settings.as_ref()) == Some(&settings) {
		return;
	}
	let mut state = current.cloned().unwrap_or_default();
	let path_var = settings.path.clone();

	// Disable everything we registered before; re-enabled below if still wanted.
	for name in &state.ours {
		if let Some(reg) = shell.builtins_mut().get_mut(name) {
			reg.set_enabled(false);
		}
	}
	state.applets.clear();

	for (provider, setting) in Provider::ALL.into_iter().zip(settings.vars.iter()) {
		let Some(resolved) = resolve(provider, setting.as_deref(), &path_var, &mut state.list_cache) else {
			continue;
		};
		for applet in resolved.applets {
			if is_excluded(provider, &applet) {
				continue;
			}
			// First provider wins (coreutils before busybox).
			if state.applets.contains_key(&applet) {
				continue;
			}
			// Never shadow a real builtin.
			let is_foreign_builtin = !state.ours.contains(&applet) && shell.builtins().get(&applet).is_some();
			if is_foreign_builtin {
				continue;
			}
			shell
				.builtins_mut()
				.register(applet.clone(), builtins::Registration::of::<UtilShim>());
			state.ours.insert(applet.clone());
			state.applets.insert(applet, (provider, resolved.binary.clone()));
		}
	}

	state.settings = Some(settings);
	shell.set_builtin_state(state);
}

/// Applets that are never registered.
fn is_excluded(provider: Provider, applet: &str) -> bool {
	// BusyBox's `bash` is really `ash`; don't let it hide a real bash on PATH.
	provider == Provider::Busybox && applet == "bash"
}

/// Interprets a provider's setting and finds its binary and applets.
fn resolve(
	provider: Provider,
	setting: Option<&str>,
	path_var: &str,
	cache: &mut HashMap<PathBuf, Vec<String>>,
) -> Option<Resolved> {
	let binary = match setting.map(str::trim) {
		None => DEFAULT_ENABLED.then(|| locate(provider, path_var)).flatten()?,
		Some(v) if is_off(v) => return None,
		Some(v) if is_on(v) => locate(provider, path_var)?,
		Some(path) => {
			let path = PathBuf::from(path);
			if !path.is_file() {
				eprintln!("kryshell: {}: {} is not a file", provider.var(), path.display());
				return None;
			}
			path
		}
	};

	let applets = match cache.get(&binary) {
		Some(list) => list.clone(),
		None => {
			let list = list_applets(&binary)?;
			cache.insert(binary.clone(), list.clone());
			list
		}
	};
	Some(Resolved { binary, applets })
}

fn is_off(v: &str) -> bool {
	matches!(v.to_ascii_lowercase().as_str(), "" | "0" | "off" | "false" | "no")
}

fn is_on(v: &str) -> bool {
	matches!(v.to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
}

/// Searches PATH, then well-known locations.
fn locate(provider: Provider, path_var: &str) -> Option<PathBuf> {
	let exts: &[&str] = if cfg!(windows) { &[".exe"] } else { &[""] };
	for dir in std::env::split_paths(path_var) {
		for name in provider.binary_names() {
			for ext in exts {
				let candidate = dir.join(format!("{name}{ext}"));
				if candidate.is_file() {
					return Some(candidate);
				}
			}
		}
	}
	provider.known_locations().into_iter().find(|p| p.is_file())
}

/// Runs `<binary> --list`; both coreutils and busybox print one applet per line.
fn list_applets(binary: &Path) -> Option<Vec<String>> {
	let output = Command::new(binary)
		.arg("--list")
		.stdin(Stdio::null())
		.stderr(Stdio::null())
		.output()
		.ok()?;
	if !output.status.success() {
		return None;
	}
	let applets = String::from_utf8_lossy(&output.stdout)
		.lines()
		.map(str::trim)
		.filter(|l| !l.is_empty() && !l.contains(char::is_whitespace))
		.map(str::to_owned)
		.collect::<Vec<_>>();
	(!applets.is_empty()).then_some(applets)
}

/// The builtin registered under every applet name. `args` excludes the name.
struct UtilShim {
	args: Vec<CommandArg>,
}

impl ParseArgs for UtilShim {
	fn content(name: &str, content_type: ContentType, _options: &ContentOptions) -> Result<String, brush_core::Error> {
		Ok(match content_type {
			ContentType::ShortDescription => format!("{name} - external utility (coreutils/busybox)\n"),
			ContentType::ShortUsage => format!("{name}: {name} [args…]\n"),
			_ => format!(
				"{name}: runs the `{name}` applet of coreutils or busybox.\n\
				 Run `{name} --help` for its own help. Configure via {COREUTILS_VAR} / {BUSYBOX_VAR}.\n"
			),
		})
	}

	fn parse(invocation: Invocation<'_>) -> Result<Self, UsageError> {
		Ok(Self {
			args: invocation.into_args(),
		})
	}
}

impl<SE: ShellExtensions> builtins::Builtin<SE> for UtilShim {
	type Error = brush_core::Error;

	async fn execute(self, context: ExecutionContext<'_, SE>) -> Result<ExecutionResult, Self::Error> {
		let name = context.command_name.clone();
		let binary = context
			.shell
			.builtin_state::<UtilState>()
			.and_then(|s| s.lookup(&name))
			.map(|(_, b)| b.to_string_lossy().into_owned());

		let Some(binary) = binary else {
			let _ = writeln!(context.stderr(), "kryshell: {name}: utility provider is gone");
			return Ok(ExecutionResult::new(127));
		};

		// argv: <binary> <applet> <args…>. The binary's own name tells the multi-call
		// dispatcher to take the applet from the second argument.
		let argv = [CommandArg::from(binary.as_str()), CommandArg::from(name.as_str())]
			.into_iter()
			.chain(self.args);

		let mut cmd = SimpleCommand::new(
			ShellForCommand::ParentShell(context.shell),
			context.params,
			binary,
			argv,
		);
		cmd.use_functions = false;
		let wait = cmd.execute().await?.wait().await?;
		Ok(wait.into())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use brush_core::ShellVariable;

	fn set(shell: &mut Shell, name: &str, value: &str) {
		shell
			.set_env_global(name, ShellVariable::new(value.to_owned()))
			.unwrap();
	}

	fn enabled(shell: &Shell, name: &str) -> bool {
		shell.builtins().get(name).is_some_and(|r| r.is_enabled())
	}

	#[test]
	fn off_values_disable_and_on_values_locate() {
		for v in ["", "0", "off", "OFF", "false", "no"] {
			assert!(is_off(v), "{v:?}");
		}
		for v in ["1", "on", "true", "YES"] {
			assert!(is_on(v), "{v:?}");
		}
	}

	/// Needs busybox on PATH; skipped otherwise.
	#[tokio::test]
	async fn toggling_variables_registers_and_unregisters_shims() {
		let mut shell = Shell::builder().build().await.unwrap();
		set(&mut shell, COREUTILS_VAR, "0");
		set(&mut shell, BUSYBOX_VAR, "1");
		sync(&mut shell);
		if !enabled(&shell, "rev") {
			eprintln!("busybox not installed; skipping");
			return;
		}
		assert!(!enabled(&shell, "bash"), "busybox bash must not be registered");

		set(&mut shell, BUSYBOX_VAR, "0");
		sync(&mut shell);
		assert!(!enabled(&shell, "rev"));

		set(&mut shell, BUSYBOX_VAR, "on");
		sync(&mut shell);
		assert!(enabled(&shell, "rev"));
	}
}
