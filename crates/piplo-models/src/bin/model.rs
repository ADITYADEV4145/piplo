use piplo_models::store::{QWEN, QWEN_4B, QWEN_TEXT, Store};
use std::{env, ffi::OsStr, io, path::Path, process::ExitCode, time::Duration};

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match run(&args.iter().map(|arg| arg.as_os_str()).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("piplo-model: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[&OsStr]) -> io::Result<()> {
    let (manifest, args) = match args {
        [flag, rest @ ..] if *flag == "--metadata" => (QWEN_TEXT, rest),
        [flag, rest @ ..] if *flag == "--metadata-4b" => (QWEN_4B, rest),
        _ => (QWEN, args),
    };
    match args {
        [command] if *command == "info" => {
            println!(
                "Source: {}\nRevision: {}\nWeight license: {}\nRuntime: {}\nDownload: {} bytes\nRepair disk: {} bytes",
                manifest.source,
                manifest.revision,
                manifest.license,
                manifest.runtime,
                manifest.download_bytes(),
                manifest.repair_disk_bytes()
            );
            for artifact in manifest.files {
                println!(
                    "{}  {}  {} bytes",
                    artifact.sha256, artifact.name, artifact.bytes
                );
            }
        }
        [command, root] if *command == "install" || *command == "repair" => {
            let store = Store::new(Path::new(root), manifest);
            if *command == "install"
                && let Ok(path) = store.active()
            {
                println!("Already verified: {}", path.display());
                return Ok(());
            }
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .https_only(true)
                .timeout_connect(Some(Duration::from_secs(15)))
                .timeout_global(Some(Duration::from_secs(3600)))
                .build()
                .into();
            let path = store.install(
                |file, offset| {
                    let (source, revision) =
                        if manifest.revision == QWEN_4B.revision && file.name == "tokenizer.json" {
                            (
                                "https://huggingface.co/Qwen/Qwen3-4B",
                                "1cfa9a7208912126459214e8b04321603b3df60c",
                            )
                        } else {
                            (manifest.source, manifest.revision)
                        };
                    let url = format!(
                        "{}/resolve/{}/{}?download=true",
                        source, revision, file.name
                    );
                    let mut request = agent.get(&url).header("accept-encoding", "identity");
                    if offset > 0 {
                        request = request.header("range", format!("bytes={offset}-"));
                    }
                    let response = request.call().map_err(io::Error::other)?;
                    let content_range = response
                        .headers()
                        .get("content-range")
                        .and_then(|v| v.to_str().ok());
                    let start = response_start(
                        response.status().as_u16(),
                        content_range,
                        offset,
                        file.bytes,
                    )?;
                    Ok((start, response.into_body().into_reader()))
                },
                progress(),
            )?;
            println!("Activated: {}", path.display());
        }
        [command, root, source] if *command == "import" => {
            let path =
                Store::new(Path::new(root), manifest).import(Path::new(source), progress())?;
            println!("Activated: {}", path.display());
        }
        [command, root] if *command == "verify" => {
            println!(
                "Verified: {}",
                Store::new(Path::new(root), manifest).active()?.display()
            );
        }
        [command, root] if *command == "remove" => {
            Store::new(Path::new(root), manifest).remove()?;
            println!("Removed.");
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Usage: piplo-model [--metadata | --metadata-4b] <info | install ROOT | repair ROOT | import ROOT DIRECTORY | verify ROOT | remove ROOT>",
            ));
        }
    }
    Ok(())
}

fn response_start(status: u16, range: Option<&str>, offset: u64, total: u64) -> io::Result<u64> {
    match status {
        200 if range.is_none() => Ok(0),
        206 if offset > 0
            && range == Some(format!("bytes {offset}-{}/{total}", total - 1).as_str()) =>
        {
            Ok(offset)
        }
        _ => Err(io::Error::other(
            "unexpected model download response or range",
        )),
    }
}

fn progress() -> impl FnMut(&'static str, u64, u64) {
    let mut previous = ("", 0);
    move |name, bytes, total| {
        let percent = bytes * 100 / total;
        if previous.0 != name || percent >= previous.1 + 10 || bytes == total {
            eprintln!("{name}: {bytes}/{total} bytes ({percent}%)");
            previous = (name, percent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::response_start;

    #[test]
    fn resume_requires_exact_range_or_full_restart() {
        assert_eq!(response_start(206, Some("bytes 4-9/10"), 4, 10).unwrap(), 4);
        assert_eq!(response_start(200, None, 4, 10).unwrap(), 0);
        assert!(response_start(206, Some("bytes 3-9/10"), 4, 10).is_err());
        assert!(response_start(206, Some("bytes 4-9/11"), 4, 10).is_err());
    }
}
