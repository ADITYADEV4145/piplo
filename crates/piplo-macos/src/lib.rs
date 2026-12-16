//! Desktop companion and its synthetic session adapter.
#![deny(unsafe_code)]
#![deny(clippy::dbg_macro)]

#[cfg(test)]
mod demo;
#[cfg(test)]
mod metrics;

#[cfg(target_os = "macos")]
mod native;

#[cfg(target_os = "macos")]
pub fn run() -> u8 {
    native::run()
}
