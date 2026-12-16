use serde_json::Value;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_piplo-cli"))
}

fn stdout(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn offline_demo_previews_cancels_chooses_and_verifies() {
    let mut child = cli()
        .arg("demo")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"Find the December report\ncancel\napprove\nanother\nchoose 2\napprove\nquit\n")
        .unwrap();
    let text = stdout(child.wait_with_output().unwrap());
    assert!(text.contains("Piplo · Offline demo (synthetic desktop)"));
    assert!(text.contains("Proposed target: December report (#1; window 10)"));
    assert!(text.contains("Simulated highlight (preview): [December report] at (80, 100)"));
    let (before, after) = text.split_once("Stopped. No pending work.").unwrap();
    assert!(!before.contains("Dispatched"));
    assert!(after.contains("Nothing to approve."));
    assert!(after.contains("#2: December report draft (window 10)"));
    assert!(after.contains("Proposed target: December report draft (#2; window 10)"));
    assert_eq!(text.matches("Dispatched").count(), 1);
    assert!(
        after.contains(
            "Dispatched simulated highlight for #2.\nVerified: December report draft (#2)."
        )
    );
}

#[test]
fn replay_subcommand_emits_stable_normalized_jsonl() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/piplo-fixtures/fixtures/desktop.jsonl");
    let run = || stdout(cli().arg("replay").arg(&path).output().unwrap());
    let trace = run();
    assert_eq!(trace, run());
    let last: Value = serde_json::from_str(trace.lines().last().unwrap()).unwrap();
    assert_eq!(last["phase"], "canceled");
    assert_eq!(last["reason"], "obsolete_reply");
    assert_eq!(last["dispatches"], 1);
}

#[test]
fn benchmark_subcommand_emits_machine_readable_evidence() {
    let text = stdout(cli().arg("bench").output().unwrap());
    let output: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(output["observations_per_flood"], 10_000);
    assert_eq!(output["cold_stress"]["peak_pending_plans"], 1);
    assert_eq!(output["cold_stress"]["effects_after_stop"], 0);
    assert_eq!(output["failures"], 0);
    assert_eq!(output["measured_trials"], 31);
    assert!(output["warm_pipeline"]["text_to_verified"]["p95_ns"].is_number());
}
