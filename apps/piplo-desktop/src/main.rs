#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    let mut args = std::env::args();
    match args.nth(1).as_deref() {
        Some("--verify-bundle") if args.next().is_none() => {
            match piplo_workflows::bundled_reports()
                .and_then(|scope| scope.compare(&["r-oct.txt", "r-nov.txt", "r-dec.txt"]))
            {
                Ok(_) => {
                    println!("Bundled synthetic reports readable.");
                    std::process::ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("Bundle verification failed: {error}");
                    std::process::ExitCode::FAILURE
                }
            }
        }
        Some("--guide-fixture") => piplo_macos::run_fixture().into(),
        Some("--skydive") if args.next().is_none() => piplo_macos::run_skydive().into(),
        Some("--skydive") => {
            eprintln!("Usage: piplo-desktop --skydive");
            std::process::ExitCode::FAILURE
        }
        Some("--skydive-selftest") => {
            match if args.next().is_none() {
                piplo_macos::skydive_selftest()
            } else {
                Err("Usage: piplo-desktop --skydive-selftest")
            } {
                Ok(()) => std::process::ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("Skydive self-test: {error}");
                    std::process::ExitCode::FAILURE
                }
            }
        }
        Some("--task-selftest") => {
            match args
                .next()
                .filter(|_| args.next().is_none())
                .ok_or("Usage: piplo-desktop --task-selftest \"<instruction>\"")
                .and_then(|instruction| piplo_macos::task_selftest(&instruction))
            {
                Ok(()) => std::process::ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("Task self-test: {error}");
                    std::process::ExitCode::FAILURE
                }
            }
        }
        Some("--mic-check") => {
            let seconds = args
                .next()
                .map_or(Some(10), |value| value.parse::<u64>().ok())
                .filter(|value| (1..=120).contains(value) && args.next().is_none());
            match seconds
                .ok_or("Usage: piplo-desktop --mic-check [1..=120 seconds]".to_owned())
                .and_then(piplo_macos::mic_check)
            {
                Ok(()) => std::process::ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("Mic check: {error}");
                    std::process::ExitCode::FAILURE
                }
            }
        }
        Some("--report-demo") => match (args.next(), args.next()) {
            (Some(output), None) => {
                piplo_macos::run_report_demo(std::path::Path::new(&output)).into()
            }
            _ => {
                eprintln!("Usage: piplo-desktop --report-demo OUTPUT_DIRECTORY");
                std::process::ExitCode::FAILURE
            }
        },
        Some("--call") => {
            let (mut root, mut idle) = (None, None);
            while let Some(flag) = args.next() {
                match flag.as_str() {
                    "--local-model" if root.is_none() => {
                        let Some(path) = args.next() else {
                            return call_usage();
                        };
                        root = Some(path.into());
                    }
                    "--idle-seconds" if idle.is_none() => {
                        idle = args
                            .next()
                            .and_then(|value| value.parse::<u64>().ok())
                            .filter(|value| (5..=3600).contains(value));
                        if idle.is_none() {
                            return call_usage();
                        }
                    }
                    _ => return call_usage(),
                }
            }
            piplo_macos::run_call(root, std::time::Duration::from_secs(idle.unwrap_or(60))).into()
        }
        Some("--voice-fixture") => match (args.next().as_deref(), args.next(), args.next()) {
            (None, None, None) => piplo_macos::run_voice_fixture(None).into(),
            (Some("--local-model"), Some(root), None) => {
                piplo_macos::run_voice_fixture(Some(root.into())).into()
            }
            _ => {
                eprintln!("Usage: piplo-desktop --voice-fixture [--local-model ROOT]");
                std::process::ExitCode::FAILURE
            }
        },
        Some("--action-fixture") => {
            let mode = match (args.next().as_deref(), args.next()) {
                (None, None) => piplo_macos::FixtureMode::Semantic,
                (Some("--scripted"), None) => piplo_macos::FixtureMode::Scripted,
                (Some("--foreground-drive"), None) => piplo_macos::FixtureMode::ForegroundDrive,
                (Some("--background-ax"), None) => piplo_macos::FixtureMode::BackgroundAx,
                _ => {
                    eprintln!(
                        "Usage: piplo-desktop --action-fixture [--scripted | --foreground-drive | --background-ax]"
                    );
                    return std::process::ExitCode::FAILURE;
                }
            };
            piplo_macos::run_action_fixture(mode).into()
        }
        _ => piplo_macos::run().into(),
    }
}

#[cfg(target_os = "macos")]
fn call_usage() -> std::process::ExitCode {
    eprintln!("Usage: piplo-desktop --call [--local-model ROOT] [--idle-seconds 5..=3600]");
    std::process::ExitCode::FAILURE
}

#[cfg(not(target_os = "macos"))]
fn main() -> std::process::ExitCode {
    eprintln!("Piplo Desktop requires macOS 14+. Try: cargo run -p piplo-cli -- demo");
    std::process::ExitCode::FAILURE
}
