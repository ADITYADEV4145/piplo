//! Desktop companion and its synthetic session adapter.
#![deny(unsafe_code)]
#![deny(clippy::dbg_macro)]

#[cfg(any(target_os = "macos", test))]
mod demo;
#[cfg(any(target_os = "macos", test))]
mod desktop_intent;
#[cfg(any(target_os = "macos", test))]
mod metrics;
#[cfg(any(target_os = "macos", test))]
mod skydive_policy;

#[cfg(target_os = "macos")]
mod native;

#[cfg(target_os = "macos")]
pub fn run() -> u8 {
    native::run(false)
}

#[cfg(target_os = "macos")]
pub fn run_skydive() -> u8 {
    native::run(true)
}

#[cfg(target_os = "macos")]
pub fn skydive_selftest() -> Result<(), &'static str> {
    native::skydive_selftest()
}

#[cfg(target_os = "macos")]
pub fn task_selftest(instruction: &str) -> Result<(), &'static str> {
    native::task_selftest(instruction)
}

#[cfg(target_os = "macos")]
pub fn run_fixture() -> u8 {
    native::run_fixture()
}

#[cfg(target_os = "macos")]
pub enum FixtureMode {
    Semantic,
    Scripted,
    ForegroundDrive,
    BackgroundAx,
}

#[cfg(target_os = "macos")]
pub fn run_action_fixture(mode: FixtureMode) -> u8 {
    native::run_action_fixture(mode)
}

#[cfg(target_os = "macos")]
pub fn run_voice_fixture(model_root: Option<std::path::PathBuf>) -> u8 {
    native::run_voice_fixture(model_root, None)
}

#[cfg(target_os = "macos")]
pub fn run_call(model_root: Option<std::path::PathBuf>, idle: std::time::Duration) -> u8 {
    native::run_voice_fixture(model_root, Some(idle))
}

#[cfg(target_os = "macos")]
pub fn mic_check(seconds: u64) -> Result<(), String> {
    native::mic_check(seconds)
}

#[cfg(target_os = "macos")]
pub fn run_report_demo(output: &std::path::Path) -> u8 {
    native::run_report_demo(output)
}
