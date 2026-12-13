pub fn get_prompt(env: &crate::environment::Environment) -> String {
	use crate::environment::EnvironmentVariableKind::{Username, WorkingDirectory};
	use gethostname::gethostname;
	format!(
		"{}@{} {} $ ",
		env.get(Username).unwrap(),
		gethostname().into_string().unwrap(),
		env.get(WorkingDirectory).unwrap()
	)
}
