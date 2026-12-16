use crate::{cloud::Selected, offline::Fixture};
use piplo_models::{Budget, CandidateId, Expected};
use piplo_planner::{ResultState, Session as Planner};
use piplo_providers::{
    Client, Fields, Keychain, Profile, Provider, Session,
    ledger::{Caps, Ledger, Unit},
};
use serde_json::json;
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

const CASES: [(&str, Option<Expected>, &str); 4] = [
    (
        "open December report",
        Some(Expected::Opened(CandidateId(1))),
        "candidate_1",
    ),
    (
        "find the report for the final month",
        Some(Expected::Highlighted(CandidateId(1))),
        "candidate_1",
    ),
    ("find the report", None, "none"),
    ("find the train timetable", None, "none"),
];

pub fn run(mut output: impl Write) -> io::Result<()> {
    for (mode, profile, provider) in [
        ("deterministic-only", Profile::Offline, Provider::OpenAi),
        ("offline", Profile::Offline, Provider::OpenAi),
        ("direct-cloud", Profile::Cloud, Provider::OpenAi),
        ("hybrid", Profile::Hybrid, Provider::Jev),
        ("luna-decisions", Profile::Cloud, Provider::LunaFixture),
    ] {
        let ledger = Ledger::default();
        let client = Client::new(Keychain, ledger.clone());
        for (task, (request, expected, label)) in CASES.iter().copied().enumerate() {
            let mut fixture = Fixture::default();
            let mut planner = Planner::default();
            let session = Session::default();
            let rows = fixture.candidates();
            let snapshot = fixture.snapshot(&rows);
            let verify = |id| rows.iter().any(|row| row.id == id);
            let budget = Budget {
                deadline: Instant::now() + Duration::from_secs(1),
                cancellation: Default::default(),
            };
            let started = Instant::now();
            let mut result = planner.propose(request, &snapshot, &budget, None, None, verify);
            let local_ns = started.elapsed().as_nanos();
            let mut bytes = 0;
            let mut requests = 0;
            let mut provider_ns = 0;
            let mut admission_ns = 0;
            let unit = if provider == Provider::Jev {
                Unit::MicroCredit
            } else {
                Unit::NanoUsd
            };
            let before = ledger
                .day(0, unit)
                .map_err(|_| io::Error::other("ledger unavailable"))?;
            if result == ResultState::DeterministicLimit && profile != Profile::Offline {
                session.set_context(profile, snapshot.binding.scope);
                let preview = session
                    .preview(
                        provider,
                        Fields {
                            request: request.into(),
                            candidates: rows
                                .iter()
                                .map(|row| (row.id, row.observed_label.into()))
                                .collect(),
                            image: None,
                        },
                        false,
                    )
                    .map_err(|e| io::Error::other(format!("{e:?}")))?;
                let response = response(provider, label);
                bytes = preview.bytes();
                requests = 1;
                let start = Instant::now();
                let decision = client
                    .replay_fixture(
                        preview,
                        0,
                        task as u64,
                        Caps {
                            per_task: 50_000_000,
                            daily: 100_000_000,
                        },
                        response.as_bytes(),
                    )
                    .map_err(|e| io::Error::other(format!("{e:?}")))?;
                provider_ns = start.elapsed().as_nanos();
                let start = Instant::now();
                result = planner.propose(
                    request,
                    &snapshot,
                    &budget,
                    Some(&mut Selected(decision)),
                    None,
                    verify,
                );
                admission_ns = start.elapsed().as_nanos();
            }
            let readback = Instant::now();
            let actual = if let ResultState::Proposal(proposal) = result {
                planner
                    .admit(proposal, &snapshot, &budget, verify)
                    .and_then(|step| {
                        fixture
                            .dispatch_and_read_back(step.expected)
                            .then_some(step.expected)
                    })
            } else {
                None
            };
            let readback_ns = readback.elapsed().as_nanos();
            if actual.is_some() && requests > 0 {
                ledger
                    .verified(0, unit)
                    .map_err(|_| io::Error::other("ledger unavailable"))?;
            }
            let after = ledger
                .day(0, unit)
                .map_err(|_| io::Error::other("ledger unavailable"))?;
            writeln!(
                output,
                "{}",
                json!({
                    "mode":mode, "task":task, "synthetic_provider_replay":true,
                    "local_ns":local_ns,"provider_ns":provider_ns,"admission_ns":admission_ns,"readback_ns":readback_ns,
                    "requests":requests,"bytes":bytes,"verified_outcome":format!("{actual:?}"),"matches_label":actual == expected,
                    "unit":format!("{unit:?}"),"fixture_spend":after.provider + after.estimated - before.provider - before.estimated,
                })
            )?;
        }
    }
    Ok(())
}

#[cfg(feature = "local-model")]
pub fn run_local(mut output: impl Write, root: &std::path::Path) -> io::Result<()> {
    use piplo_models::{
        DecisionInput,
        quantized_metadata::{QUALIFIED_MARGIN, QuantizedMetadata},
    };
    let time_budget = || Budget {
        deadline: Instant::now() + Duration::from_secs(120),
        cancellation: Default::default(),
    };
    let mut system = sysinfo::System::new();
    system.refresh_memory();
    let start = Instant::now();
    let model = QuantizedMetadata::load_installed(root, system.total_memory(), &time_budget())
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    let load_ns = start.elapsed().as_nanos();
    run(&mut output)?;
    for (task, (request, expected, _)) in CASES.iter().copied().enumerate() {
        let mut fixture = Fixture::default();
        let mut planner = Planner::default();
        let rows = fixture.candidates();
        let snap = fixture.snapshot(&rows);
        let verify = |id| rows.iter().any(|row| row.id == id);
        let budget = time_budget();
        let start = Instant::now();
        let mut result = planner.propose(request, &snap, &budget, None, None, verify);
        let local_ns = start.elapsed().as_nanos();
        let mut model_ns = 0;
        let mut admission_ns = 0;
        if result == ResultState::DeterministicLimit {
            let start = Instant::now();
            let input = DecisionInput {
                request,
                candidates: &rows,
            };
            let decision = model
                .score(&input, &budget)
                .and_then(|scores| QuantizedMetadata::select(&input, &scores, QUALIFIED_MARGIN))
                .map_err(|e| io::Error::other(format!("{e:?}")))?;
            model_ns = start.elapsed().as_nanos();
            let start = Instant::now();
            result = planner.propose(
                request,
                &snap,
                &budget,
                Some(&mut Selected(decision)),
                None,
                verify,
            );
            admission_ns = start.elapsed().as_nanos();
        }
        let start = Instant::now();
        let actual = if let ResultState::Proposal(proposal) = result {
            planner
                .admit(proposal, &snap, &budget, verify)
                .and_then(|step| {
                    fixture
                        .dispatch_and_read_back(step.expected)
                        .then_some(step.expected)
                })
        } else {
            None
        };
        writeln!(
            output,
            "{}",
            json!({
                "mode":"offline-qwen3-4b", "task":task, "synthetic_provider_replay":false,
                "model_load_ns":if task == 0 {load_ns} else {0},
                "local_ns":local_ns, "model_ns":model_ns, "admission_ns":admission_ns,
                "readback_ns":start.elapsed().as_nanos(), "requests":0, "bytes":0,
                "fixture_spend":0,"verified_outcome":format!("{actual:?}"),"matches_label":actual == expected
            })
        )?;
    }
    Ok(())
}

fn response(provider: Provider, label: &str) -> String {
    match provider {
        Provider::LunaFixture => json!({
            "model":"gpt-6-luna",
            "answers":[{"type":"choice","name":"target","choice":label,"confidence":1.0,"probabilities":[{"value":label,"probability":1.0}]}],
            "usage":{"input_tokens":100,"output_tokens":10,"total_tokens":110,
                "input_tokens_details":{"cached_tokens":0,"cache_write_tokens":0},
                "output_tokens_details":{"reasoning_tokens":0}}
        }).to_string(),
        Provider::Jev => json!({"code":0,"data":{"creditsUsed":1,"result":{
            "answers":{"target":{"type":"choice","choice":label}},
            "usage":{"input_tokens":100,"output_tokens":10}
        }}})
        .to_string(),
        Provider::OpenAi => format!(
            "data: {}\n\n",
            json!({"type":"response.completed","response":{
                "status":"completed","output":[{"type":"message","role":"assistant","status":"completed",
                    "content":[{"type":"output_text","text":json!({"choice":label}).to_string()}]}],
                "usage":{"input_tokens":100,"output_tokens":10}
            }})
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn compares_identical_cases_without_using_network() {
        let mut output = Vec::new();
        run(&mut output).unwrap();
        let rows: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows.len(), 20);
        assert!(
            rows[..8]
                .iter()
                .all(|row| row["requests"] == 0 && row["fixture_spend"] == 0)
        );
        assert!(rows[8..].iter().all(|row| row["matches_label"] == true));
        assert_eq!(rows[9]["fixture_spend"], 400_000);
        assert_eq!(rows[13]["fixture_spend"], 1_000_000);
        assert_eq!(rows[17]["fixture_spend"], 15_000);
    }
}
