use piplo_perception::{Scope, Window};
use piplo_speech::{
    Command, Moonshine, Outcome, Segment, Segmenter, StopDetector, Turn, complete_endpoint, parse,
};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const CLIPS: &[(&str, &str)] = &[
    ("december", "Open the December report"),
    ("correction", "Wait the November one"),
    ("correction-clear", "Wait the November one"),
    ("stop", "Stop"),
    ("dictation", "Dictate the word stop"),
    ("noisy", "Find the November report"),
    ("pause", "Show me the December report"),
];
const SCOPE: Scope = Scope {
    window: Window {
        pid: 1,
        process_started: 1,
        id: 1,
    },
    generation: 1,
};

fn pcm(wav: &[u8]) -> Vec<f32> {
    assert_eq!(&wav[..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    let mut payload = &wav[12..];
    while !payload.is_empty() {
        let len = u32::from_le_bytes(payload[4..8].try_into().unwrap()) as usize;
        if &payload[..4] == b"fmt " {
            assert_eq!(&payload[8..16], &[1, 0, 1, 0, 128, 62, 0, 0]);
            assert_eq!(&payload[22..24], &[16, 0]);
        } else if &payload[..4] == b"data" {
            return payload[8..8 + len]
                .chunks_exact(2)
                .map(|x| f32::from(i16::from_le_bytes([x[0], x[1]])) / 32768.)
                .collect();
        }
        payload = &payload[8 + len + len % 2..];
    }
    panic!("missing PCM data");
}

fn words(text: &str) -> Vec<String> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn edits(expected: &[String], actual: &[String]) -> usize {
    let mut costs: Vec<_> = (0..=actual.len()).collect();
    for (i, a) in expected.iter().enumerate() {
        let mut diagonal = std::mem::replace(&mut costs[0], i + 1);
        for (j, b) in actual.iter().enumerate() {
            let cost = (diagonal + usize::from(a != b))
                .min(costs[j] + 1)
                .min(costs[j + 1] + 1);
            diagonal = std::mem::replace(&mut costs[j + 1], cost);
        }
    }
    costs[actual.len()]
}

fn p95(data: &mut [Duration]) -> Option<u128> {
    data.sort_unstable();
    data.get((data.len() * 95).div_ceil(100).saturating_sub(1))
        .map(Duration::as_millis)
}

fn saturated_stop(detector: &StopDetector) {
    let audio = pcm(include_bytes!("../clips/stop.wav"));
    let mut results = Vec::new();
    let mut inhibition = Vec::new();
    let mut rejected = 0;
    for _ in 0..20 {
        std::thread::scope(|scope| {
            let (jobs, input) = mpsc::sync_channel(1);
            let (ready, worker_ready) = mpsc::sync_channel(0);
            let (release, worker_release) = mpsc::sync_channel(0);
            let worker = scope.spawn(move || {
                let running: piplo_speech::Plan = input.recv().unwrap();
                ready.send(()).unwrap();
                worker_release.recv().unwrap();
                [running, input.recv().unwrap()]
            });
            let start = Instant::now();
            let mut turn = Turn::new(SCOPE);
            let Outcome::Planned(plan) = turn.submit("open December", start) else {
                unreachable!()
            };
            jobs.send(plan).unwrap();
            worker_ready.recv().unwrap();
            jobs.send(plan).unwrap();
            assert!(matches!(
                jobs.try_send(plan),
                Err(mpsc::TrySendError::Full(_))
            ));

            let mut segmenter = Segmenter::default();
            let mut stopped = false;
            for (i, &sample) in audio.iter().enumerate() {
                let at = start + Duration::from_nanos(i as u64 * 62_500);
                segmenter.push(sample, at, |event| {
                    if let Segment::Candidate { audio, last_voice } = event {
                        let started = Instant::now();
                        if detector.detects(audio) {
                            let stop_signal = Instant::now();
                            assert_eq!(turn.stop(), Outcome::Stopped);
                            inhibition.push(stop_signal.elapsed());
                            results.push(at - last_voice + started.elapsed());
                            stopped = true;
                        }
                    }
                });
                if stopped {
                    break;
                }
            }
            release.send(()).unwrap();
            for late in worker.join().unwrap() {
                rejected +=
                    usize::from(turn.dispatch(late, SCOPE, Instant::now()) == Outcome::Idle);
            }
            assert!(
                stopped,
                "lexical Stop did not inhibit the saturated planner"
            );
        });
    }
    assert_eq!(rejected, 40);
    println!(
        "saturated_planner_trials={} queued_or_inflight_replies_rejected={rejected} lexical_cancel_p95_ms={:?} stop_to_inhibition_p95_ns={:?}",
        results.len(),
        p95(&mut results),
        {
            inhibition.sort_unstable();
            inhibition.get(18).map(Duration::as_nanos)
        }
    );
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args_os()
        .nth(1)
        .ok_or("provide a Moonshine Tiny model directory")?;
    let start = Instant::now();
    let model = Moonshine::load(Path::new(&dir))?;
    println!("cold_model_load_ms={}", start.elapsed().as_millis());
    let mut stats = [0; 7];
    let mut partial = Vec::new();
    let mut warm = Vec::new();
    let mut stops = Vec::new();
    let mut fast = Vec::new();
    let mut lexical = Vec::new();
    let mut lexical_misses = 0;
    let mut lexical_false = 0;
    let detector = StopDetector::default();
    let mut required_replays_passed = true;
    for &(name, expected) in CLIPS {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("clips");
        let mut samples = pcm(&std::fs::read(dir.join(format!("{name}.wav")))?);
        samples.resize(samples.len() + 8_000, 0.);
        let mut segmenter = Segmenter::default();
        let start = Instant::now();
        let mut first = None;
        let mut committed = None;
        let mut actions = Vec::new();
        let mut detected = false;
        let mut turn = Turn::new(SCOPE);
        let Outcome::Planned(held) = turn.submit("open December", start) else {
            unreachable!()
        };
        for (i, value) in samples.into_iter().enumerate() {
            let at = start + Duration::from_nanos(i as u64 * 62_500);
            let mut accepted = false;
            segmenter.push(value, at, |event| match event {
                Segment::Onset | Segment::Continued => {
                    turn.interrupt();
                    assert_eq!(turn.dispatch(held, SCOPE, at), Outcome::Idle);
                }
                Segment::Partial { audio, .. } if first.is_none() => {
                    let start_decode = Instant::now();
                    if model
                        .decode(audio)
                        .is_ok_and(|text| !text.trim().is_empty())
                    {
                        first = Some(at - start + start_decode.elapsed());
                    }
                }
                Segment::Candidate { audio, last_voice } | Segment::End { audio, last_voice } => {
                    let start_decode = Instant::now();
                    let candidate = matches!(event, Segment::Candidate { .. });
                    if !detected && detector.detects(audio) {
                        detected = true;
                        lexical.push(at - last_voice + start_decode.elapsed());
                    }
                    let text = if candidate {
                        model.decode_candidate(audio)
                    } else {
                        model.decode_endpoint(audio)
                    }
                    .unwrap_or_else(|error| {
                        eprintln!("{name}: local decode failed: {error}");
                        String::new()
                    });
                    if candidate && !complete_endpoint(&text) {
                        return;
                    }
                    accepted = candidate;
                    let mut dispatch = false;
                    let action = parse(&text);
                    match turn.submit(&text, at) {
                        Outcome::Planned(plan) => {
                            dispatch = turn.dispatch(plan, SCOPE, at) != Outcome::Idle
                        }
                        Outcome::Stopped => stops.push(at - last_voice + start_decode.elapsed()),
                        _ => {}
                    }
                    if dispatch || matches!(action, Command::Cancel | Command::Dictation) {
                        actions.push(action);
                    }
                    let elapsed = at - last_voice + start_decode.elapsed();
                    if dispatch && parse(&text) == parse(expected) {
                        warm.push(elapsed);
                        if candidate {
                            fast.push(elapsed);
                        }
                    }
                    if committed.is_none() {
                        committed = Some((String::new(), 0));
                    }
                    if let Some((previous, prior_delay)) = committed.as_mut() {
                        if !previous.is_empty() {
                            previous.push_str(" | ");
                        }
                        previous.push_str(&text);
                        *prior_delay = elapsed.as_millis();
                    }
                }
                Segment::Partial { .. } => {}
            });
            if accepted {
                segmenter.clear();
            }
        }
        let (text, delay) = committed.unwrap_or_default();
        let reference = words(expected);
        let want = parse(expected);
        let correct = actions == [want];
        if matches!(name, "pause" | "correction") {
            required_replays_passed &= correct && !detected;
        }
        stats[0] += edits(&reference, &words(&text));
        stats[1] += reference.len();
        stats[2] += usize::from(correct);
        let target = |command| match command {
            Command::Open(report)
            | Command::Find(report)
            | Command::Show(report)
            | Command::Correction(report) => Some(report),
            _ => None,
        };
        stats[3] += usize::from(
            actions
                .iter()
                .copied()
                .any(|action| target(action).is_some() && target(action) != target(want)),
        );
        let stopped = actions.contains(&Command::Cancel);
        lexical_misses += usize::from(!detected && want == Command::Cancel);
        lexical_false += usize::from(detected && want != Command::Cancel);
        stats[4] += usize::from(stopped && want != Command::Cancel);
        stats[5] += usize::from(!stopped && want == Command::Cancel);
        stats[6] += usize::from(target(want).is_some());
        partial.extend(first);
        println!(
            "{name}: expected={expected:?} heard={text:?} endpoint_to_result_ms={delay} lexical_stop={detected} {}",
            if correct { "ok" } else { "REPLAY" }
        );
    }
    let [edits, tokens, correct, wrong, false_stops, missed, targets] = stats;
    println!(
        "WER={edits}/{tokens} intent_accuracy={correct}/{} wrong_target={wrong}/{targets} false_stop={false_stops}/{} missed_stop={missed}/1",
        CLIPS.len(),
        CLIPS.len() - 1
    );
    println!(
        "first_partial_ms_p95={:?} warm_last_voiced_to_dispatch_ms_p95={:?} cancel_ms_p95={:?}",
        p95(&mut partial),
        p95(&mut warm),
        p95(&mut stops)
    );
    println!(
        "fast_endpoint_p95_ms={:?} lexical_stop_ms_p95={:?} lexical_false={lexical_false}/{} lexical_missed={lexical_misses}/1",
        p95(&mut fast),
        p95(&mut lexical),
        CLIPS.len() - 1
    );
    saturated_stop(&detector);
    if !required_replays_passed || lexical_false != 0 || lexical_misses != 0 {
        return Err("paused-utterance or independent Stop corpus regression".into());
    }
    Ok(())
}
