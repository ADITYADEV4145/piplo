#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    let mut args = std::env::args();
    match args.nth(1).as_deref() {
        Some("--guide-fixture") => piplo_macos::run_fixture().into(),
        Some("--action-fixture") => {
            let mode = match (args.next().as_deref(), args.next()) {
                (None, None) => piplo_macos::FixtureMode::Semantic,
                (Some("--scripted"), None) => piplo_macos::FixtureMode::Scripted,
                (Some("--foreground-drive"), None) => piplo_macos::FixtureMode::ForegroundDrive,
                _ => {
                    eprintln!(
                        "Usage: piplo-desktop --action-fixture [--scripted | --foreground-drive]"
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
