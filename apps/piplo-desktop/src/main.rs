#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    let mut args = std::env::args();
    match args.nth(1).as_deref() {
        Some("--guide-fixture") => piplo_macos::run_fixture().into(),
        Some("--action-fixture") => {
            let scripted = match (args.next().as_deref(), args.next()) {
                (None, None) => false,
                (Some("--scripted"), None) => true,
                _ => {
                    eprintln!("Usage: piplo-desktop --action-fixture [--scripted]");
                    return std::process::ExitCode::FAILURE;
                }
            };
            piplo_macos::run_action_fixture(scripted).into()
        }
        _ => piplo_macos::run().into(),
    }
}

#[cfg(not(target_os = "macos"))]
fn main() -> std::process::ExitCode {
    eprintln!("Piplo Desktop requires macOS 14+. Try: cargo run -p piplo-cli -- demo");
    std::process::ExitCode::FAILURE
}
