use brush_builtins::ShellBuilderExt as _;
use std::io::{IsTerminal, Read};
use std::path::PathBuf;

mod alias;
mod builtins;
mod completion;
mod cursor;
mod editing;
pub mod files;
mod fscache;
mod highlight;
mod paste;
mod posix;
mod prompt;
mod repl;
mod shell;
mod source;
mod terminal;
mod utils;
mod wrappers;

const USAGE: &str = "usage: krsh [--posix] [-c command [name [args…]]] [script [args…]]";

pub fn new_session_id() -> String {
	uuid::Uuid::now_v7().simple().to_string()
}

/// What this invocation should do.
enum Mode {
	Interactive,
	/// `krsh -c 'cmd' [$0 [args…]]`
	Command {
		command: String,
		args: Vec<String>,
	},
	/// `krsh script.sh [args…]`
	Script {
		path: PathBuf,
		args: Vec<String>,
	},
	/// Commands piped into stdin.
	Stdin,
}

/// What to run, and how.
struct Invocation {
	mode: Mode,
	/// `--posix`, see [`posix`].
	posix: bool,
}

fn parse_args() -> Result<Invocation, String> {
	let mut args = std::env::args();
	let argv0 = args.next();
	let mut posix = posix::implied(argv0.as_deref());
	let mut args = args.peekable();
	// Long options come first, before `-c` or the script.
	while args.next_if(|arg| arg == "--posix").is_some() {
		posix = true;
	}
	let mode = match args.next().as_deref() {
		None if std::io::stdin().is_terminal() => Mode::Interactive,
		None => Mode::Stdin,
		Some("-c") => {
			let command = args.next().ok_or("-c: option requires an argument")?;
			Mode::Command {
				command,
				args: args.collect(),
			}
		}
		Some("-h" | "--help") => {
			println!("{USAGE}");
			std::process::exit(0);
		}
		Some("--version") => {
			println!("kryshell {}", env!("CARGO_PKG_VERSION"));
			std::process::exit(0);
		}
		Some("--") => match args.next() {
			None if std::io::stdin().is_terminal() => Mode::Interactive,
			None => Mode::Stdin,
			Some(path) => Mode::Script {
				path: PathBuf::from(path),
				args: args.collect(),
			},
		},
		Some(flag) if flag.starts_with('-') && flag != "-" => return Err(format!("{flag}: invalid option\n{USAGE}")),
		Some(path) => Mode::Script {
			path: PathBuf::from(path),
			args: args.collect(),
		},
	};
	Ok(Invocation { mode, posix })
}

async fn build_shell(
	interactive: bool,
	posix: bool,
	shell_args: Option<Vec<String>>,
) -> Result<shell::Shell, brush_core::Error> {
	let builtin_set = if posix {
		brush_builtins::BuiltinSet::ShMode
	} else {
		brush_builtins::BuiltinSet::BashMode
	};
	let mut shell = brush_core::Shell::builder_with_extensions::<shell::Extensions>()
		.interactive(interactive)
		.posix(posix)
		.sh_mode(posix)
		// kryshell sources its own startup files (env.krsh, conf.d, config.krsh, ~/.krshrc).
		.profile(brush_core::ProfileLoadBehavior::Skip)
		.rc(brush_core::RcLoadBehavior::Skip)
		.shell_name(if posix { "sh" } else { "krsh" }.to_owned())
		.maybe_shell_args(shell_args)
		.shell_product_display_str(format!("kryshell {}", env!("CARGO_PKG_VERSION")))
		.default_builtins(builtin_set)
		.build()
		.await?;

	// Source files command by command, so aliases they define work further down.
	// `source` is bash's name for `.`; POSIX has only `.`.
	let registry = shell.builtins_mut();
	registry.register(
		".",
		brush_core::builtins::Registration::of::<source::Source>().special(),
	);
	if posix {
		posix::install(&mut shell);
	} else {
		registry.register(
			"source",
			brush_core::builtins::Registration::of::<source::Source>().special(),
		);
		registry.register(
			"clear",
			brush_core::builtins::Registration::of::<builtins::clear::Clear>(),
		);
		builtins::shopt::install(&mut shell);
	}
	Ok(shell)
}

fn main() {
	// Ctrl-C goes to every process on the console; the shell itself must survive it.
	#[cfg(windows)]
	let _ = ctrlc::set_handler(|| {});

	let Invocation { mode, posix } = parse_args().unwrap_or_else(|err| {
		eprintln!("krsh: {err}");
		std::process::exit(2);
	});
	let interactive = matches!(mode, Mode::Interactive);

	// With job control, every foreground command gets its own process group and the
	// terminal is handed to it and back. That only works if the shell leads its own
	// foreground group and ignores SIGTTOU; without this, commands get stopped by
	// SIGTTOU as soon as they start and the shell waits on them forever.
	let terminal = if interactive {
		brush_core::terminal::TerminalControl::acquire()
			.inspect_err(|err| eprintln!("krsh: cannot take control of the terminal: {err}"))
			.ok()
	} else {
		None
	};

	let rt = tokio::runtime::Builder::new_multi_thread()
		.enable_all()
		.build()
		.expect("failed to start the async runtime");

	let shell_args = match &mode {
		Mode::Command { args, .. } if !args.is_empty() => Some(args.clone()),
		Mode::Script { args, .. } => Some(args.clone()),
		_ => None,
	};
	let mut shell = rt
		.block_on(build_shell(interactive, posix, shell_args))
		.unwrap_or_else(|err| {
			eprintln!("krsh: cannot create shell: {err}");
			std::process::exit(1);
		});

	if !posix {
		rt.block_on(files::config::source_startup_files(&mut shell, interactive));
	} else if interactive {
		rt.block_on(posix::source_env_file(&mut shell));
	}
	utils::sync(&mut shell);

	let status = match mode {
		Mode::Interactive => repl::run(&rt, shell, &new_session_id()),
		Mode::Command { command, .. } => {
			let result = rt.block_on(shell.run_dash_c_command(command));
			report(&shell, result)
		}
		Mode::Script { path, args } => {
			let result = rt.block_on(shell.run_script(&path, args.into_iter()));
			report(&shell, result)
		}
		Mode::Stdin => {
			let mut input = String::new();
			if let Err(err) = std::io::stdin().read_to_string(&mut input) {
				eprintln!("krsh: cannot read stdin: {err}");
				std::process::exit(1);
			}
			let params = shell.default_exec_params();
			let source_info = brush_core::SourceInfo::from("stdin");
			let result =
				rt.block_on(shell.run_string(files::config::normalize_line_endings(&input), &source_info, &params));
			report(&shell, result)
		}
	};

	// Hand the terminal back to whoever had it (process::exit skips destructors).
	drop(terminal);
	std::process::exit(i32::from(status));
}

/// Prints a top-level error and turns the outcome into an exit status.
fn report(shell: &shell::Shell, result: Result<brush_core::ExecutionResult, brush_core::Error>) -> u8 {
	match result {
		Ok(_) => shell.last_exit_status(),
		Err(err) => {
			let mut stderr = shell.stderr();
			let _ = shell.display_error(&mut stderr, &err);
			1
		}
	}
}
