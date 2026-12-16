use piplo_models::{
    Budget, Cancellation, Candidate, CandidateId, Decision, DecisionInput,
    quantized_metadata::QuantizedMetadata,
};
use std::{
    env, fs,
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<bool, String> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [weights, tokenizer, dataset, margin] = args.as_slice() else {
        return Err("Usage: gguf_eval WEIGHTS TOKENIZER DEV_OR_HELD_TSV calibrate|MARGIN".into());
    };
    let frozen = if margin == "calibrate" {
        None
    } else {
        Some(
            margin
                .parse::<f32>()
                .ok()
                .filter(|n| n.is_finite() && *n >= 0.0)
                .ok_or("Invalid margin")?,
        )
    };
    let data = fs::read_to_string(dataset).map_err(|e| e.to_string())?;
    let start = Instant::now();
    let budget = Budget {
        deadline: start + Duration::from_secs(600),
        cancellation: Cancellation::default(),
    };
    let model = QuantizedMetadata::load(Path::new(weights), Path::new(tokenizer), &budget)
        .map_err(|e| format!("{e:?}"))?;
    println!("load_ms={}", start.elapsed().as_millis());
    let mut rows = Vec::new();
    let mut first_ms = None;
    let mut warm = Vec::new();
    for line in data.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let [category, expected, request, labels @ ..] = fields.as_slice() else {
            return Err(format!("Invalid row: {line}"));
        };
        let expected: u16 = expected
            .parse()
            .map_err(|_| format!("Invalid expected ID: {line}"))?;
        if expected as usize > labels.len() || !(2..=8).contains(&labels.len()) {
            return Err(format!("Invalid labels: {line}"));
        }
        let candidates: Vec<_> = labels
            .iter()
            .enumerate()
            .map(|(i, &observed_label)| Candidate {
                id: CandidateId(i as u16 + 1),
                observed_label,
            })
            .collect();
        let input = DecisionInput {
            request,
            candidates: &candidates,
        };
        let at = Instant::now();
        let scores = model
            .score(&input, &budget)
            .map_err(|e| format!("{category}: {e:?}"))?;
        first_ms.get_or_insert_with(|| start.elapsed().as_millis());
        warm.push(at.elapsed().as_millis());
        rows.push((*category, *request, candidates, scores, expected));
    }
    let count = |margin| -> Result<(usize, usize, usize, usize), String> {
        let mut counts = (0, 0, 0, 0);
        for (category, request, candidates, scores, expected) in &rows {
            let input = DecisionInput {
                request,
                candidates,
            };
            let decision =
                QuantizedMetadata::select(&input, scores, margin).map_err(|e| format!("{e:?}"))?;
            match decision {
                Decision::Select(id) if id.0 == *expected => counts.0 += 1,
                Decision::Select(_) => counts.3 += 1,
                Decision::Clarify if *expected == 0 => counts.1 += 1,
                Decision::Clarify => counts.2 += 1,
            }
            if frozen.is_some() {
                println!(
                    "{category} expected={expected} decision={decision:?} scores={scores:.3?}"
                );
            }
        }
        Ok(counts)
    };
    let (margin, selected, abstained, missed, wrong) = if let Some(margin) = frozen {
        let (selected, abstained, missed, wrong) = count(margin)?;
        (margin, selected, abstained, missed, wrong)
    } else {
        let mut best = None;
        for margin in [
            0.,
            0.05,
            0.1,
            0.2,
            0.3,
            0.5,
            0.75,
            1.,
            1.5,
            2.,
            3.,
            f32::MAX,
        ] {
            let (selected, abstained, missed, wrong) = count(margin)?;
            println!(
                "dev margin={margin} selected={selected} correct_abstentions={abstained} missed={missed} wrong={wrong}"
            );
            if wrong == 0 && best.is_none_or(|(_, previous, _, _, _)| selected > previous) {
                best = Some((margin, selected, abstained, missed, wrong));
            }
        }
        best.ok_or("No calibration threshold")?
    };
    if rows.is_empty() {
        return Err("No evaluation cases".into());
    }
    warm.sort_unstable();
    let qualified = frozen.is_some()
        && rows.len() >= 30
        && wrong == 0
        && selected > 0
        && selected * 5 >= (selected + missed + wrong) * 4;
    println!(
        "margin={margin} selected={selected} abstention={} correct_abstentions={abstained} missed={missed} wrong={wrong} total={} first_typed_ms={} warm_p50_ms={} warm_p95_ms={} qualified={qualified}",
        abstained + missed,
        rows.len(),
        first_ms.ok_or("No cases")?,
        warm[warm.len() / 2],
        warm[(warm.len() * 95).div_ceil(100) - 1]
    );
    Ok(frozen.is_none() || qualified)
}
