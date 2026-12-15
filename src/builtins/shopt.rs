//! `shopt`, as brush's, but it sees and changes the real `expand_aliases` while
//! kryshell has switched brush's own alias expansion off (see [`crate::alias`]).

use brush_core::builtins::{Builtin, ContentOptions, ContentType, Invocation, ParseArgs, Registration, UsageError};
use brush_core::commands::CommandArg;
use brush_core::{ExecutionContext, ExecutionResult, Shell, ShellExtensions};

/// brush's own `shopt`.
#[derive(Clone)]
struct Original<SE: ShellExtensions>(Registration<SE>);

/// Replaces the registered `shopt` with the wrapper. Call once, after building the shell.
pub fn install<SE: ShellExtensions>(shell: &mut Shell<SE>) {
	let Some(original) = shell.builtins().get("shopt").cloned() else {
		return;
	};
	shell.set_builtin_state(Original(original));
	shell.builtins_mut().register("shopt", Registration::of::<Shopt>());
}

pub struct Shopt {
	args: Vec<CommandArg>,
}

impl ParseArgs for Shopt {
	fn content(name: &str, content_type: ContentType, options: &ContentOptions) -> Result<String, brush_core::Error> {
		// Same help as brush's `shopt`.
		brush_builtins::default_builtins::<brush_core::extensions::DefaultShellExtensions>(
			brush_builtins::BuiltinSet::BashMode,
		)
		.get("shopt")
		.map_or_else(|| Ok(String::new()), |reg| reg.content(name, content_type, options))
	}

	fn parse(invocation: Invocation<'_>) -> Result<Self, UsageError> {
		Ok(Self {
			args: invocation.into_args(),
		})
	}
}

impl<SE: ShellExtensions> Builtin<SE> for Shopt {
	type Error = brush_core::Error;

	async fn execute(self, context: ExecutionContext<'_, SE>) -> Result<ExecutionResult, Self::Error> {
		let Some(Original(original)) = context.shell.builtin_state::<Original<SE>>().cloned() else {
			return Ok(ExecutionResult::new(1));
		};
		// Show and change the user's setting, not the one kryshell switched off.
		let suspended = crate::alias::is_suspended(context.shell);
		if suspended {
			context.shell.options_mut().expand_aliases = true;
		}

		let args = std::iter::once(CommandArg::from(context.command_name.as_str()))
			.chain(self.args)
			.collect();
		let inner = ExecutionContext {
			shell: &mut *context.shell,
			command_name: context.command_name.clone(),
			params: context.params.clone(),
		};
		let result = original.execute(inner, args).await;

		if suspended {
			let wanted = context.shell.options().expand_aliases;
			crate::alias::set_wanted(context.shell, wanted);
		}
		result
	}
}
