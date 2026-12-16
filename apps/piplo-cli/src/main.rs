mod cloud;
mod cloud_eval;
mod demo;
mod offline;
mod workflows;

use piplo_fixtures::{benchmark, replay};
use std::env;
use std::fs::File;
use std::io::{self, BufReader, Write};
use std::process::ExitCode;

const USAGE: &str = "Usage: piplo-cli <demo | offline | profiles | cloud-eval | report-demo | teach | replay <fixture.jsonl> | bench>";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("piplo-cli: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> io::Result<()> {
    let arguments: Vec<_> = env::args_os().skip(1).collect();
    let mut output = io::stdout().lock();
    match arguments.as_slice() {
        [command] if command == "demo" => demo::run(io::stdin().lock(), &mut output),
        [command] if command == "offline" => offline::run(io::stdin().lock(), &mut output),
        [command] if command == "profiles" => cloud::run(&mut output),
        [command] if command == "report-demo" => workflows::demo(io::stdin().lock(), &mut output),
        [command, arguments @ ..] if command == "teach" => {
            workflows::teach(arguments, io::stdin().lock(), &mut output)
        }
        [command] if command == "cloud-eval" => cloud_eval::run(&mut output),
        #[cfg(feature = "local-model")]
        [command, flag, root] if command == "cloud-eval" && flag == "--local-model" => {
            cloud_eval::run_local(&mut output, std::path::Path::new(root))
        }
        [command, path] if command == "replay" => {
            replay::run(BufReader::new(File::open(path)?), &mut output)
        }
        [command] if command == "bench" => {
            serde_json::to_writer(&mut output, &benchmark::run()?)?;
            writeln!(output)
        }
        [command] if command == "--help" || command == "-h" => writeln!(output, "{USAGE}"),
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE)),
    }
}
