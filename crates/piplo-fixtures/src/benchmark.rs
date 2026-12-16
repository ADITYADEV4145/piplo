use crate::{DEMO_TITLE, FakeDesktop, Layout, VirtualClock, snapshot};
use piplo_core::{Intent, MonoMillis, Outcome, Phase, Reason, SessionId};
use piplo_runtime::{Clock, PendingCounts, Runtime};
use serde::Serialize;
use std::io;
use std::sync::mpsc::sync_channel;
use std::thread;
use std::time::{Duration, Instant};

pub const FLOOD_OBSERVATIONS: u64 = 10_000;
const WARM_UP_TRIALS: usize = 3;
const MEASURED_TRIALS: usize = 31;
const WORKER_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Serialize)]
pub struct StressSample {
    flood_ns: u128,
    stop_to_inhibition_ns: u128,
    peak_retained_observations: u8,
    peak_pending_plans: u8,
    peak_pending_approvals: u8,
    peak_pending_verifications: u8,
    last_revision: u64,
    effects_after_stop: u64,
}

/// Run a real worker with explicit rendezvous, not a sleep or a timing assertion.
pub fn stress_once() -> io::Result<StressSample> {
    let mut runtime = Runtime::new(SessionId(1), VirtualClock::default());
    let desktop = FakeDesktop::default();
    runtime.observe(snapshot(Layout::Initial, 1, MonoMillis(0)));
    runtime.begin();
    runtime.submit(Intent::find_report(DEMO_TITLE).expect("valid synthetic title"));
    let (submitted, job) = runtime.take_plan();
    let job = job.ok_or_else(|| io::Error::other("missing benchmark job"))?;

    thread::scope(|scope| {
        let (ready_tx, ready_rx) = sync_channel(0);
        let (release_tx, release_rx) = sync_channel(0);
        let worker = scope.spawn(move || -> io::Result<_> {
            ready_tx.send(()).map_err(io::Error::other)?;
            release_rx
                .recv_timeout(WORKER_TIMEOUT)
                .map_err(io::Error::other)?;
            Ok(job.resolve())
        });
        ready_rx
            .recv_timeout(WORKER_TIMEOUT)
            .map_err(io::Error::other)?;

        let mut peak = submitted.pending;
        let start = Instant::now();
        for revision in 2..=FLOOD_OBSERVATIONS + 1 {
            let update = runtime.observe(snapshot(Layout::Moved, revision, runtime.clock().now()));
            check(
                update.reason == Reason::Accepted,
                "flood observation rejected",
            )?;
            peak.observations = peak.observations.max(update.pending.observations);
            peak.plans = peak.plans.max(update.pending.plans);
            peak.approvals = peak.approvals.max(update.pending.approvals);
            peak.verifications = peak.verifications.max(update.pending.verifications);
        }
        let flood_ns = start.elapsed().as_nanos();
        let last_revision = runtime
            .observation()
            .expect("at least one observation")
            .revision()
            .0;
        check(
            last_revision == FLOOD_OBSERVATIONS + 1,
            "latest observation was not retained",
        )?;
        check(
            peak == PendingCounts {
                observations: 1,
                plans: 1,
                approvals: 0,
                verifications: 0,
            },
            "flood exceeded pending-work bounds",
        )?;

        let start = Instant::now();
        let stopped = runtime.cancel();
        let stop_to_inhibition_ns = start.elapsed().as_nanos();
        check(
            stopped.phase == Phase::Canceled
                && stopped.pending
                    == PendingCounts {
                        observations: 1,
                        ..PendingCounts::default()
                    }
                && runtime.outcome() == Some(Outcome::Canceled),
            "stop did not clear work with the planner blocked",
        )?;

        release_tx.send(()).map_err(io::Error::other)?;
        let reply = worker
            .join()
            .map_err(|_| io::Error::other("planner thread panicked"))??;
        let delivered = runtime.receive_plan(reply);
        check(
            delivered.reason == Reason::ObsoleteReply
                && runtime.approval().is_none()
                && runtime.receipt().is_none()
                && runtime.take_plan().1.is_none(),
            "late planner reply produced work",
        )?;
        Ok(StressSample {
            flood_ns,
            stop_to_inhibition_ns,
            peak_retained_observations: peak.observations,
            peak_pending_plans: peak.plans,
            peak_pending_approvals: peak.approvals,
            peak_pending_verifications: peak.verifications,
            last_revision,
            effects_after_stop: desktop.dispatches(),
        })
    })
}

fn check(condition: bool, failure: &str) -> io::Result<()> {
    if condition {
        Ok(())
    } else {
        Err(io::Error::other(failure))
    }
}

#[derive(Serialize)]
struct PipelineSample {
    text_to_proposal_ns: u128,
    text_to_verified_ns: u128,
}

fn pipeline_once() -> io::Result<PipelineSample> {
    let observation = snapshot(Layout::Initial, 1, MonoMillis(0));
    let mut runtime = Runtime::new(SessionId(1), VirtualClock::default());
    let mut desktop = FakeDesktop::default();
    desktop.replace(observation.clone());
    runtime.observe(observation);
    runtime.begin();
    let start = Instant::now();
    runtime.submit(Intent::find_report(DEMO_TITLE).expect("valid synthetic title"));
    let job = runtime
        .take_plan()
        .1
        .ok_or_else(|| io::Error::other("missing pipeline job"))?;
    runtime.receive_plan(job.resolve());
    let approval = runtime
        .approval()
        .ok_or_else(|| io::Error::other("missing synthetic proposal"))?;
    let text_to_proposal_ns = start.elapsed().as_nanos();
    runtime.approve(approval, &mut desktop);
    let receipt = runtime
        .receipt()
        .ok_or_else(|| io::Error::other("synthetic dispatch rejected"))?;
    let verified = runtime.verify(receipt, desktop.highlighted());
    let text_to_verified_ns = start.elapsed().as_nanos();
    check(
        verified.reason == Reason::Verified && desktop.dispatches() == 1,
        "synthetic highlight was not verified",
    )?;
    Ok(PipelineSample {
        text_to_proposal_ns,
        text_to_verified_ns,
    })
}

#[derive(Serialize)]
struct Distribution {
    p50_ns: u128,
    p95_ns: u128,
}

fn distribution(samples: impl Iterator<Item = u128>) -> Distribution {
    let mut sorted: Vec<_> = samples.collect();
    sorted.sort_unstable();
    let percentile = |p: usize| sorted[(p * sorted.len()).div_ceil(100) - 1];
    Distribution {
        p50_ns: percentile(50),
        p95_ns: percentile(95),
    }
}

#[derive(Serialize)]
pub struct Benchmark {
    schema: u8,
    environment: &'static str,
    observations_per_flood: u64,
    warm_up_trials: usize,
    measured_trials: usize,
    failures: u64,
    cold_pipeline: PipelineSample,
    cold_stress: StressSample,
    warm_pipeline: PipelineDistributions,
    warm_stress: StressDistributions,
}

#[derive(Serialize)]
struct PipelineDistributions {
    text_to_proposal: Distribution,
    text_to_verified: Distribution,
}

#[derive(Serialize)]
struct StressDistributions {
    observation_flood: Distribution,
    stop_to_inhibition: Distribution,
}

pub fn run() -> io::Result<Benchmark> {
    let cold_pipeline = pipeline_once()?;
    let cold_stress = stress_once()?;
    for _ in 0..WARM_UP_TRIALS {
        pipeline_once()?;
        stress_once()?;
    }
    let mut pipelines = Vec::with_capacity(MEASURED_TRIALS);
    let mut stresses = Vec::with_capacity(MEASURED_TRIALS);
    for _ in 0..MEASURED_TRIALS {
        pipelines.push(pipeline_once()?);
        stresses.push(stress_once()?);
    }
    Ok(Benchmark {
        schema: 1,
        environment: concat!(env!("CARGO_PKG_NAME"), "/synthetic"),
        observations_per_flood: FLOOD_OBSERVATIONS,
        warm_up_trials: WARM_UP_TRIALS,
        measured_trials: MEASURED_TRIALS,
        failures: 0,
        cold_pipeline,
        cold_stress,
        warm_pipeline: PipelineDistributions {
            text_to_proposal: distribution(
                pipelines.iter().map(|sample| sample.text_to_proposal_ns),
            ),
            text_to_verified: distribution(
                pipelines.iter().map(|sample| sample.text_to_verified_ns),
            ),
        },
        warm_stress: StressDistributions {
            observation_flood: distribution(stresses.iter().map(|sample| sample.flood_ns)),
            stop_to_inhibition: distribution(
                stresses.iter().map(|sample| sample.stop_to_inhibition_ns),
            ),
        },
    })
}
