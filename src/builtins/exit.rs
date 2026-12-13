pub fn exit(args: Vec<String>) -> ! {
	let code = args.get(1).and_then(|s| s.parse::<i32>().ok()).unwrap_or(0);
	std::process::exit(code);
}
