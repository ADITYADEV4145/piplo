#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    let mut args = std::env::args();
    match args.nth(1).as_deref() {
        Some("--guide-fixture") => piplo_macos::run_fixture().into(),
        Some("--action-fixture") => piplo_macos::run_action_fixture().into(),
        _ => piplo_macos::run().into(),
    }
}

#[cfg(not(target_os = "macos"))]
fn main() -> std::process::ExitCode {
    eprintln!("Piplo Desktop requires macOS 14+. Try: cargo run -p piplo-cli -- demo");
    std::process::ExitCode::FAILURE
}
