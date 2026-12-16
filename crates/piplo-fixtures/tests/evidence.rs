use piplo_fixtures::{benchmark, replay};
use serde_json::Value;

const DESKTOP: &str = include_str!("../fixtures/desktop.jsonl");

fn trace() -> Vec<u8> {
    let mut output = Vec::new();
    replay::run(DESKTOP.as_bytes(), &mut output).unwrap();
    output
}

#[test]
fn replay_is_deterministic_and_exposes_motion_clarification_and_stop() {
    let first = trace();
    assert_eq!(first, trace());
    let events: Vec<Value> = std::str::from_utf8(&first)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events[5]["reason"], "obsolete_reply");
    assert_eq!(events[7]["choices"][0]["bounds"][0], 520);
    assert_eq!(events[8]["phase"], "verifying");
    assert_eq!(events[8]["dispatches"], 1);
    assert_eq!(events[9]["reason"], "verified");
    assert_eq!(events[14]["reason"], "ambiguous");
    assert_eq!(events[14]["choices"][0]["id"], 1);
    assert_eq!(events[14]["choices"][1]["id"], 4);
    assert_eq!(events[17]["cancel_at_ms"], 107);
    assert_eq!(events[18]["reason"], "obsolete_reply");
    assert_eq!(events[18]["dispatches"], 1);
    assert_eq!(events[18]["pending"]["plans"], 0);
}

#[test]
fn replay_rejects_unknown_payloads_backward_time_and_oversized_lines() {
    for input in [
        br#"{"at_ms":0,"event":{"type":"begin","title":"not synthetic"}}"#.to_vec(),
        b"{\"at_ms\":2,\"event\":{\"type\":\"begin\"}}\n{\"at_ms\":1,\"event\":{\"type\":\"cancel\"}}".to_vec(),
        vec![b' '; 1_025],
    ] {
        let error = replay::run(input.as_slice(), Vec::new()).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(error.to_string().starts_with("line "));
    }
}

#[test]
fn flood_keeps_one_snapshot_and_one_job_and_stops_before_releasing_worker() {
    let sample = serde_json::to_value(benchmark::stress_once().unwrap()).unwrap();
    assert_eq!(sample["peak_retained_observations"], 1);
    assert_eq!(sample["peak_pending_plans"], 1);
    assert_eq!(sample["last_revision"], 10_001);
    assert_eq!(sample["effects_after_stop"], 0);
}
