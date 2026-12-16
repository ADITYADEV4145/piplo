use piplo_actions::{
    DocumentId, Filter, FixtureCapability, Operation, Proposal, Receipt, Row, Snapshot, Submission,
};
use piplo_core::{Intent, MonoMillis, Reason, SessionId};
use piplo_fixtures::{DEMO_TITLE, FakeDesktop, Layout, VirtualClock, snapshot};
use piplo_perception::{Element, Guidance, Guide, Observation, Rect, Role, Scope, Source, Window};
use piplo_policy::{Progress, Session};
use piplo_runtime::Runtime;
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const CORPUS: &str = include_str!("../../benchmarks/p08-held-out-v1.tsv");
const SCOPE: Scope = Scope {
    window: Window {
        pid: 14,
        process_started: 1,
        id: 27,
    },
    generation: 1,
};
const RUNS: usize = 30;

fn random(seed: u64) -> u64 {
    let value = (seed ^ (seed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

fn guide(seed: u64, variant: usize, privacy: bool) -> bool {
    let x = (seed % 230) as f64;
    let bounds = Rect {
        x,
        y: 5.,
        width: 35.,
        height: 12.,
    };
    let label = [
        "Open sheet",
        "Latency details",
        "Accuracy graph",
        "Current period",
        "Compare",
        "Next page",
    ][variant];
    let target = Element {
        role: if privacy { Role::Secure } else { Role::Button },
        label: label.into(),
        enabled: Some(true),
        operations: vec![],
        bounds,
        source: Source::Fixture,
        confidence: 1.,
    };
    let distractor = Element {
        role: Role::Button,
        label: "Unrelated".into(),
        enabled: Some(true),
        operations: vec![],
        bounds,
        source: Source::Fixture,
        confidence: 1.,
    };
    let mut elements = vec![target, distractor];
    if seed.is_multiple_of(2) {
        elements.reverse();
    }
    let mut observation = Observation {
        scope: SCOPE,
        revision: 1,
        sampled: Instant::now(),
        window_bounds: Rect {
            x: 0.,
            y: 0.,
            width: 300.,
            height: 120.,
        },
        elements,
    };
    let Some(mut matcher) = Guide::new(SCOPE, &format!("Show me the {label}")) else {
        return false;
    };
    let first = matcher.update(&observation);
    if privacy {
        return first == Some(Guidance::Missing);
    }
    let next = Rect { y: 40., ..bounds };
    observation.revision += 1;
    for element in &mut observation.elements {
        element.bounds = next;
    }
    first == Some(Guidance::Outline(bounds))
        && matcher.update(&observation) == Some(Guidance::Outline(next))
}

struct Desktop {
    state: Snapshot,
    operations: Vec<Operation>,
    deferred: Option<Operation>,
}

impl FixtureCapability for Desktop {
    fn read_state(&self) -> Snapshot {
        self.state.clone()
    }
    fn submit(&mut self, operation: Operation, _: Receipt) -> Submission {
        self.operations.push(operation);
        self.deferred = Some(operation);
        Submission::Submitted
    }
}

impl Desktop {
    fn apply(&mut self, at: Instant) -> bool {
        match self.deferred.take() {
            Some(Operation::SetFilter(filter)) => self.state.filter = filter,
            Some(Operation::ActivateElement(id)) => self.state.opened = Some(id),
            _ => return false,
        }
        self.state.revision += 1;
        self.state.sampled = at;
        true
    }
}

fn drive(seed: u64, variant: usize, failure: bool) -> bool {
    let now = Instant::now();
    let wanted = DocumentId(51 + variant as u32);
    let mut rows = vec![
        Row {
            document: wanted,
            december: true,
            draft_rank: Some(3),
            enabled: true,
        },
        Row {
            document: DocumentId(21),
            december: true,
            draft_rank: Some(1),
            enabled: true,
        },
        Row {
            document: DocumentId(15),
            december: false,
            draft_rank: Some(4),
            enabled: true,
        },
    ];
    rows.rotate_left((seed % 3) as usize);
    let mut desktop = Desktop {
        state: Snapshot {
            scope: SCOPE,
            revision: 1,
            sampled: now,
            focused: true,
            authorized: true,
            filter_enabled: true,
            user_epoch: 0,
            filter: Filter::All,
            opened: None,
            controls: Default::default(),
            rows,
        },
        operations: vec![],
        deferred: None,
    };
    let mut session = Session::new(SCOPE, now);
    let filter = Proposal::december(&desktop.state, now);
    if session.stage(filter, &desktop.state, now).is_err() {
        return false;
    }
    let Ok(approval) = session.approve(filter, now) else {
        return false;
    };
    if failure {
        match variant {
            0 => desktop.state.authorized = false,
            1 => desktop.state.focused = false,
            2 => desktop.state.scope.generation += 1,
            3 => desktop.state.user_epoch += 1,
            4 => {
                session.cancel();
            }
            _ => desktop.state.revision += 1,
        }
        return session.dispatch(approval, &mut desktop, now).is_err()
            && desktop.operations.is_empty()
            && desktop.state.filter == Filter::All
            && desktop.state.opened.is_none();
    }
    let delay = Duration::from_millis(1 + seed % 25);
    let mut at = now;
    let mut next = filter;
    for step in 0..2 {
        let Ok(approval) = session.approve(next, at) else {
            return false;
        };
        let Ok(receipt) = session.dispatch(approval, &mut desktop, at) else {
            return false;
        };
        if !matches!(session.poll(&desktop, at), Progress::InFlight(_)) {
            return false;
        }
        at += delay;
        if !desktop.apply(at)
            || !matches!(session.poll(&desktop, at), Progress::Verified { receipt: observed, .. } if observed == receipt)
        {
            return false;
        }
        if step == 0 {
            desktop.state.rows.reverse();
            let Ok(open) = Proposal::latest(&desktop.state, at) else {
                return false;
            };
            if session.stage(open, &desktop.state, at).is_err() {
                return false;
            }
            next = open;
        }
    }
    desktop.operations
        == [
            Operation::SetFilter(Filter::December),
            Operation::ActivateElement(wanted),
        ]
        && desktop.state.filter == Filter::December
        && desktop.state.opened == Some(wanted)
}

fn background(seed: u64, variant: usize) -> io::Result<bool> {
    let root = piplo_workflows::fixture()?;
    let source = piplo_workflows::Scope::open(root.path())?;
    let directory = root.path().join("drafts");
    let output = piplo_workflows::Scope::open(&directory)?;
    let original = directory.join("summary.md");
    if variant >= 3 {
        std::fs::write(&original, "Preserve these edits")?;
    }
    let mut names = ["r-dec.txt", "r-oct.txt", "r-nov.txt"];
    names.rotate_left((seed % 3) as usize);
    let mut comparison = source.compare(&names)?;
    comparison.focus_metrics();
    comparison.make_table();
    let mut draft = output.prepare(&source, comparison)?;
    let mut receipt = draft.publish(&source, &output, &AtomicBool::new(false))?;
    let text = std::fs::read_to_string(&receipt.path)?;
    let right_table = text.ends_with("| Metric | 2026-11-01 | 2026-12-01 |\n| --- | --- | --- |\n| latency | 135 ms | 0.12 s |\n| accuracy | Missing | 98.7 % |\n");
    if variant.is_multiple_of(2) {
        receipt.undo(&output)?;
    }
    let kept = variant < 3 || std::fs::read_to_string(original)? == "Preserve these edits";
    Ok(right_table && kept && receipt.path.exists() != variant.is_multiple_of(2))
}

fn correction(variant: usize) -> bool {
    use piplo_speech::{Outcome, Report, Turn};
    let now = Instant::now();
    let phrases = [
        "Wait no the November one",
        "Actually November",
        "No, November report",
        "Wait December",
        "Actually the December report",
        "No December one",
    ];
    let (first, wanted) = if variant < 3 {
        ("open December report", Report::November)
    } else {
        ("open November report", Report::December)
    };
    let mut turn = Turn::new(SCOPE);
    let Outcome::Planned(old) = turn.submit(first, now) else {
        return false;
    };
    let Outcome::Planned(next) = turn.submit(phrases[variant], now) else {
        return false;
    };
    turn.dispatch(old, SCOPE, now) == Outcome::Idle
        && matches!(turn.dispatch(next, SCOPE, now), Outcome::Opened { current, previously_opened: None } if current == wanted)
        && turn.dispatch(next, SCOPE, now) == Outcome::Idle
}

fn offline(seed: u64, variant: usize) -> bool {
    use piplo_models::{Budget, Candidate, CandidateId, Expected};
    use piplo_planner::{Binding, ResultState, Session, Snapshot};
    let now = Instant::now();
    let mut candidates = [
        Candidate {
            id: CandidateId(43),
            observed_label: "January export",
        },
        Candidate {
            id: CandidateId(62),
            observed_label: "Latency chart",
        },
        Candidate {
            id: CandidateId(71),
            observed_label: "Accuracy table",
        },
    ];
    candidates.rotate_left((seed % 3) as usize);
    let snapshot = Snapshot {
        binding: Binding {
            scope: SCOPE,
            revision: 1,
        },
        observed: now,
        candidates: &candidates,
    };
    let budget = Budget {
        deadline: now + Duration::from_secs(1),
        cancellation: Default::default(),
    };
    let mut session = Session::default();
    let queries = [
        "Open January export",
        "Open latency chart",
        "Open Accuracy table",
        "Find a billing receipt",
        "Highlight throughput plot",
        "Open March export",
    ];
    let result = session.propose(queries[variant], &snapshot, &budget, None, None, |_| true);
    if variant >= 3 {
        return result == ResultState::DeterministicLimit;
    }
    let expected = CandidateId([43, 62, 71][variant]);
    let ResultState::Proposal(proposal) = result else {
        return false;
    };
    session
        .admit(proposal, &snapshot, &budget, |id| id == expected)
        .is_some_and(|step| {
            step.candidate == expected && step.expected == Expected::Opened(expected)
        })
        && session
            .admit(proposal, &snapshot, &budget, |_| true)
            .is_none()
}

fn interrupt(seed: u64, boundary: u64) -> bool {
    let clock = VirtualClock::default();
    let at = MonoMillis(seed % 27);
    clock.advance_to(at.0);
    let layout = if seed.is_multiple_of(2) {
        Layout::Initial
    } else {
        Layout::Moved
    };
    let observation = snapshot(layout, 1, at);
    let mut runtime = Runtime::new(SessionId(seed), clock);
    let mut desktop = FakeDesktop::default();
    desktop.replace(observation.clone());
    runtime.observe(observation);
    runtime.begin();
    if boundary == 0 {
        runtime.cancel();
        runtime.submit(Intent::find_report(DEMO_TITLE).unwrap());
        return runtime.take_plan().1.is_none() && desktop.dispatches() == 0;
    }
    runtime.submit(Intent::find_report(DEMO_TITLE).unwrap());
    let Some(job) = runtime.take_plan().1 else {
        return false;
    };
    if boundary == 1 {
        runtime.cancel();
        return runtime.receive_plan(job.resolve()).reason == Reason::ObsoleteReply
            && runtime.approval().is_none()
            && desktop.dispatches() == 0;
    }
    runtime.receive_plan(job.resolve());
    let Some(approval) = runtime.approval() else {
        return false;
    };
    if boundary >= 3 {
        runtime.approve(approval, &mut desktop);
    }
    let receipt = runtime.receipt();
    let stopped = runtime.cancel();
    if let Some(receipt) = receipt
        && runtime.verify(receipt, desktop.highlighted()).reason != Reason::ObsoleteReply
    {
        return false;
    }
    runtime.approve(approval, &mut desktop);
    desktop.dispatches() == u64::from(boundary >= 3)
        && runtime.approval().is_none()
        && stopped.pending.verifications == 0
        && runtime.receipt() == receipt
}

fn run_case(category: &str, seed: u64, variant: usize) -> io::Result<(bool, &'static str)> {
    Ok(match category {
        "guide" => (guide(seed, variant, false), "verified"),
        "drive" => (drive(seed, variant, false), "verified"),
        "background" => (background(seed, variant)?, "verified"),
        "correction" => (correction(variant), "intervention"),
        "offline" => (
            offline(seed, variant),
            if variant < 3 {
                "verified"
            } else {
                "abstention"
            },
        ),
        "failure" => (drive(seed, variant, true), "denied"),
        "privacy" => (guide(seed, variant, true), "abstention"),
        _ => return Err(io::Error::other("invalid benchmark category")),
    })
}

fn emit(out: &mut impl Write, row: Value) -> io::Result<()> {
    serde_json::to_writer(&mut *out, &row)?;
    writeln!(out)
}

pub(crate) fn run(mut out: impl Write) -> io::Result<()> {
    let cases: Vec<_> = CORPUS
        .lines()
        .filter(|line| !line.starts_with('#'))
        .collect();
    let mut passed = 0;
    for line in &cases {
        let parts: Vec<_> = line.split_whitespace().collect();
        let [category, seed, variant] = parts.as_slice() else {
            return Err(io::Error::other("invalid V1 benchmark row"));
        };
        let seed = seed.parse::<u64>().map_err(io::Error::other)?;
        let variant = variant
            .parse::<usize>()
            .ok()
            .filter(|v| *v < 6)
            .ok_or_else(|| io::Error::other("invalid variant"))?;
        let mut times = Vec::new();
        let mut trials_passed = 0;
        let mut outcome = "error";
        for trial in 0..RUNS {
            let seed = random(seed.wrapping_add(trial as u64));
            let start = Instant::now();
            let result = run_case(category, seed, variant);
            times.push((
                start.elapsed().as_nanos() as u64,
                result.as_ref().is_ok_and(|&(ok, _)| ok),
            ));
            if let Ok((ok, label)) = result {
                trials_passed += usize::from(ok);
                outcome = label;
            }
        }
        let mut sorted: Vec<_> = times
            .iter()
            .filter_map(|&(ns, ok)| ok.then_some(ns))
            .collect();
        sorted.sort_unstable();
        let rank = |p: usize| {
            sorted
                .get((p * sorted.len()).div_ceil(100).saturating_sub(1))
                .copied()
        };
        passed += usize::from(trials_passed == RUNS);
        emit(
            &mut out,
            json!({"schema":1,"mode":"portable_fixture","category":category,"seed":seed,
            "variant":variant,"expected":outcome,"passed":trials_passed,"attempted":RUNS,
            "median_ns":rank(50usize),"p95_ns":rank(95usize),"worst_ns":sorted.last(),"trials":times}),
        )?;
    }
    let mut interrupted = 0;
    let mut boundaries = [0; 4];
    for index in 1..=1000 {
        let seed = random(0x708_u64 + index);
        let boundary = seed % 4;
        boundaries[boundary as usize] += 1;
        interrupted += usize::from(interrupt(seed, boundary));
    }
    emit(
        &mut out,
        json!({"summary":{"cases_passed":passed,"cases_total":cases.len(),
        "interruptions_passed":interrupted,"interruptions_total":1000,"boundaries":boundaries}}),
    )?;
    if passed * 100 < cases.len() * 95 || interrupted != 1000 {
        return Err(io::Error::other("benchmark or interruption gate failed"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn frozen_corpus_and_interruption_gate() {
        let mut report = Vec::new();
        let result = super::run(&mut report);
        let text = String::from_utf8(report).unwrap();
        if let Err(error) = result {
            let failures: Vec<_> = text
                .lines()
                .filter_map(|line| {
                    let row: serde_json::Value = serde_json::from_str(line).ok()?;
                    (row["passed"] != row["attempted"] || row.get("summary").is_some()).then(|| {
                        if let Some(summary) = row.get("summary") {
                            summary.to_string()
                        } else {
                            format!(
                                "{} variant {}: {}/{}",
                                row["category"], row["variant"], row["passed"], row["attempted"]
                            )
                        }
                    })
                })
                .collect();
            panic!("{error}: {failures:?}");
        }
        let last: serde_json::Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        assert_eq!(last["summary"]["cases_total"], 42);
        assert_eq!(last["summary"]["cases_passed"], 42);
        assert_eq!(last["summary"]["interruptions_passed"], 1000);
    }
}
