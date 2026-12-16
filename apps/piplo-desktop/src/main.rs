#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    piplo_macos::run().into()
}

#[cfg(not(target_os = "macos"))]
fn main() -> std::process::ExitCode {
    eprintln!("Piplo Desktop requires macOS 14+. Try: cargo run -p piplo-cli -- demo");
    std::process::ExitCode::FAILURE
}
