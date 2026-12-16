mod lifecycle;
mod notices;
mod package;
mod suite;

use std::{env, io, process::ExitCode};

fn run() -> io::Result<()> {
    let arguments: Vec<_> = env::args().skip(1).collect();
    match arguments.as_slice() {
        [command] if command == "bench" => suite::run(io::stdout().lock()),
        [command] if command == "notices" => notices::generate(),
        [command, out] if command == "package" => package::run(std::path::Path::new(out)),
        [command, bundle, root] if command == "bundle-test" => {
            lifecycle::run(std::path::Path::new(bundle), std::path::Path::new(root))
        }
        _ => Err(io::Error::other(
            "usage: cargo run -p xtask -- bench | notices | package NEW_OUTPUT_DIRECTORY | bundle-test SOURCE_APP NEW_TEST_DIRECTORY",
        )),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("xtask: {error}");
            ExitCode::FAILURE
        }
    }
}
