use std::fs::File;
use std::io;
use std::io::Write;
use std::io::{Error, ErrorKind, Read};
use std::path::PathBuf;

pub fn read_file_or_create(path: &PathBuf, not_found_prompt: &str) -> io::Result<String> {
	let file = File::open(path);
	if file.is_err() {
		println!("{}", not_found_prompt);
		let result = File::create_new(path);
		if result.is_err() {
			return Err(Error::from(ErrorKind::PermissionDenied));
		}
	}
	let mut buf = String::new();
	let result = file?.read_to_string(&mut buf);
	if result.is_err() {
		return Err(Error::new(ErrorKind::Other, "Illegal encoding"));
	}
	Ok(buf)
}

pub fn write_to_file(path: &PathBuf, contents: &str) -> io::Result<()> {
	std::fs::write(path, contents)
}

pub fn append_to_file(path: &PathBuf, contents: &str) -> io::Result<()> {
	let mut file = std::fs::OpenOptions::new().append(true).open(path)?;

	if let Err(e) = writeln!(file, "{}", contents) {
		return Err(e)
	}
	Ok(())
}
