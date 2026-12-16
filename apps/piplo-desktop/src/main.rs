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
        Some("--report-demo") => match (args.next(), args.next()) {
            (Some(output), None) => {
                piplo_macos::run_report_demo(std::path::Path::new(&output)).into()
            }
            _ => {
                eprintln!("Usage: piplo-desktop --report-demo OUTPUT_DIRECTORY");
                std::process::ExitCode::FAILURE
            }
        },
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

#[cfg(not(target_os = "macos"))]
fn main() -> std::process::ExitCode {
    eprintln!("Piplo Desktop requires macOS 14+. Try: cargo run -p piplo-cli -- demo");
    std::process::ExitCode::FAILURE
}
