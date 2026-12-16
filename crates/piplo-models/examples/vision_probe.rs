use piplo_models::{
    Budget, Cancellation, Candidate, CandidateId, Crop, DecisionInput, DecisionModel,
    GroundingModel, vision::ExperimentalQwen,
};
use std::{
    env,
    path::Path,
    time::{Duration, Instant},
};

fn main() -> std::process::ExitCode {
    let Some(path) = env::args_os().nth(1) else {
        eprintln!("Usage: vision_probe INSTALLED_MODEL_ROOT");
        return std::process::ExitCode::FAILURE;
    };
    let start = Instant::now();
    let budget = Budget {
        deadline: start + Duration::from_secs(180),
        cancellation: Cancellation::default(),
    };
    let mut model = match ExperimentalQwen::load(Path::new(&path), 16 << 30, &budget, |stage| {
        eprintln!("{stage}")
    }) {
        Ok(model) => model,
        Err(error) => {
            eprintln!("{error:?}");
            return std::process::ExitCode::FAILURE;
        }
    };
    println!("load_ms={}", start.elapsed().as_millis());
    model.enable_probe_diagnostics();
    let candidates = [
        Candidate {
            id: CandidateId(23),
            observed_label: "November report",
        },
        Candidate {
            id: CandidateId(27),
            observed_label: "December report",
        },
    ];
    let warm = Instant::now();
    let text = model.decide(
        &DecisionInput {
            request: "Which report covers the final month of the year?",
            candidates: &candidates,
        },
        &budget,
    );
    println!(
        "text={text:?} inference_ms={} first_decision_ms={}",
        warm.elapsed().as_millis(),
        start.elapsed().as_millis()
    );
    let pixels: Vec<u8> = (0..256 * 256)
        .flat_map(|i| {
            if i < 256 * 128 {
                [220, 20, 20]
            } else {
                [20, 20, 220]
            }
        })
        .collect();
    let warm = Instant::now();
    let visual = model.ground(
        &DecisionInput {
            request: "Which row is blue?",
            candidates: &candidates,
        },
        &Crop {
            width: 256,
            height: 256,
            rgb: &pixels,
        },
        &budget,
    );
    println!(
        "visual={visual:?} inference_ms={}",
        warm.elapsed().as_millis()
    );
    if text == Ok(piplo_models::Decision::Select(CandidateId(27)))
        && visual == Ok(piplo_models::Decision::Select(CandidateId(27)))
    {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
