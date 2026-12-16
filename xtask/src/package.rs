use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPORTS: &[&str] = &["r-dec.txt", "r-nov.txt", "r-oct.txt"];
const ZIP: &str = "Piplo-unsigned-arm64.zip";

fn plist(version: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>piplo-desktop</string>
    <key>CFBundleIdentifier</key><string>org.piplo.desktop</string>
    <key>CFBundleName</key><string>Piplo</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>{version}</string>
    <key>CFBundleVersion</key><string>{version}</string>
    <key>LSMinimumSystemVersion</key><string>14.0</string>
    <key>LSUIElement</key><true/>
    <key>NSMicrophoneUsageDescription</key><string>Piplo listens only when you turn on the microphone.</string>
    <key>NSSpeechRecognitionUsageDescription</key><string>Piplo uses Apple on-device recognition for offline dictation.</string>
</dict>
</plist>
"#
    )
}

pub(crate) fn checked(command: &mut Command) -> io::Result<Output> {
    let output = command.output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "{:?} failed: {}",
            command.get_program(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output)
}

pub(crate) fn run(destination: &Path) -> io::Result<()> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "packaging requires Apple Silicon macOS 14+",
        ));
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()?;
    if destination.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "use a new output directory",
        ));
    }
    let commit = checked(
        Command::new("git")
            .current_dir(&root)
            .args(["rev-parse", "HEAD"]),
    )?;
    let changes = checked(
        Command::new("git")
            .current_dir(&root)
            .args(["status", "--porcelain"]),
    )?;
    checked(
        Command::new("cargo")
            .current_dir(&root)
            .env("MACOSX_DEPLOYMENT_TARGET", "14.0")
            .args([
                "build",
                "--release",
                "--locked",
                "--target-dir",
                "target",
                "-p",
                "piplo-desktop",
            ]),
    )?;
    let binary = root.join("target/release/piplo-desktop");
    checked(
        Command::new("/usr/bin/lipo")
            .arg(&binary)
            .args(["-verify_arch", "arm64"]),
    )?;
    fs::create_dir(destination)?;
    let contents = destination.join("Piplo.app/Contents");
    let executable = contents.join("MacOS");
    let resources = contents.join("Resources/reports");
    fs::create_dir_all(&executable)?;
    fs::create_dir_all(&resources)?;
    for notice in ["LICENSE-MIT", "LICENSE-APACHE", "THIRD-PARTY-NOTICES.md"] {
        fs::copy(root.join(notice), contents.join("Resources").join(notice))?;
    }
    fs::copy(binary, executable.join("piplo-desktop"))?;
    for report in REPORTS {
        fs::copy(
            root.join("crates/piplo-workflows/fixtures").join(report),
            resources.join(report),
        )?;
    }
    let info = contents.join("Info.plist");
    fs::write(&info, plist(VERSION))?;
    checked(Command::new("/usr/bin/plutil").arg("-lint").arg(info))?;
    checked(
        Command::new("/usr/bin/ditto")
            .current_dir(destination)
            .args(["-c", "-k", "--keepParent", "Piplo.app", ZIP]),
    )?;
    let checksum = checked(
        Command::new("/usr/bin/shasum")
            .current_dir(destination)
            .args(["-a", "256", ZIP]),
    )?;
    fs::write(destination.join("SHA256SUMS"), checksum.stdout)?;
    fs::write(
        destination.join("build.txt"),
        format!(
            "version={VERSION}\ncommit={}\ndirty={}\narchitecture=arm64\nminimum_macos=14.0\nsigning=no Developer ID signature\nnotarized=false\n",
            String::from_utf8_lossy(&commit.stdout).trim(),
            !changes.stdout.is_empty(),
        ),
    )?;
    println!(
        "Local unsigned artifact: {}",
        destination.join(ZIP).display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn bundle_metadata_identifies_macos_target_and_permission() {
        let plist = super::plist("1.2.3");
        assert!(plist.contains("<key>CFBundleExecutable</key><string>piplo-desktop</string>"));
        assert!(plist.contains("<key>CFBundleShortVersionString</key><string>1.2.3</string>"));
        assert!(plist.contains("<key>LSMinimumSystemVersion</key><string>14.0</string>"));
        assert!(plist.contains("<key>NSMicrophoneUsageDescription</key>"));
        assert!(plist.contains("<key>NSSpeechRecognitionUsageDescription</key>"));
    }
}
