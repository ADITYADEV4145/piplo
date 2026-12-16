use crate::{DEMO_TITLE, FakeDesktop, Layout, VirtualClock, snapshot};
use piplo_core::{Intent, SessionId, TargetId, TargetRef};
use piplo_runtime::{Clock, PlanJob, Runtime, Update};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

const MAX_LINE_BYTES: u64 = 1_024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    at_ms: u64,
    event: Event,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Event {
    Observe { layout: Layout, revision: u64 },
    Begin {},
    FindDecember {},
    TakePlan {},
    DeliverPlan {},
    Choose { target: ExampleTarget },
    Approve {},
    Verify {},
    Cancel {},
    Tick {},
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ExampleTarget {
    Original,
    Draft,
    November,
    Duplicate,
}

impl ExampleTarget {
    fn id(self) -> TargetId {
        TargetId(match self {
            Self::Original => 1,
            Self::Draft => 2,
            Self::November => 3,
            Self::Duplicate => 4,
        })
    }
}

#[derive(Default)]
struct Replay {
    desktop: FakeDesktop,
    held: Option<PlanJob>,
}

impl Replay {
    fn apply(
        &mut self,
        runtime: &mut Runtime<VirtualClock>,
        event: Event,
    ) -> io::Result<(&'static str, Update)> {
        Ok(match event {
            Event::Observe { layout, revision } => {
                let observation = snapshot(layout, revision, runtime.clock().now());
                let update = runtime.observe(observation.clone());
                if update.reason == piplo_core::Reason::Accepted {
                    self.desktop.replace(observation);
                }
                ("observe", update)
            }
            Event::Begin {} => ("begin", runtime.begin()),
            Event::FindDecember {} => (
                "find_december",
                runtime.submit(Intent::find_report(DEMO_TITLE).expect("valid synthetic title")),
            ),
            Event::TakePlan {} => {
                if self.held.is_some() {
                    return Err(invalid("the synthetic worker is already holding a job"));
                }
                let (update, job) = runtime.take_plan();
                self.held = job;
                ("take_plan", update)
            }
            Event::DeliverPlan {} => {
                let job = self
                    .held
                    .take()
                    .ok_or_else(|| invalid("no held plan to deliver"))?;
                ("deliver_plan", runtime.receive_plan(job.resolve()))
            }
            Event::Choose { target } => {
                let key = runtime
                    .clarification_key()
                    .ok_or_else(|| invalid("no clarification to choose from"))?;
                ("choose", runtime.choose(key, target.id()))
            }
            Event::Approve {} => {
                let approval = runtime
                    .approval()
                    .ok_or_else(|| invalid("no proposal to approve"))?;
                ("approve", runtime.approve(approval, &mut self.desktop))
            }
            Event::Verify {} => {
                let receipt = runtime
                    .receipt()
                    .ok_or_else(|| invalid("no receipt to verify"))?;
                (
                    "verify",
                    runtime.verify(receipt, self.desktop.highlighted()),
                )
            }
            Event::Cancel {} => {
                let update = runtime.cancel();
                self.desktop.clear_highlight();
                ("cancel", update)
            }
            Event::Tick {} => ("tick", runtime.tick()),
        })
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn target_json(target: &TargetRef) -> Value {
    json!({
        "id": target.id.0,
        "window": target.window.0,
        "revision": target.revision.0,
        "bounds": [target.bounds.x, target.bounds.y, target.bounds.width, target.bounds.height],
    })
}

/// Streams bounded JSONL using fixture-only layouts, IDs, and virtual timestamps.
pub fn run(mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    let mut runtime = Runtime::new(SessionId(1), VirtualClock::default());
    let mut replay = Replay::default();
    let mut line = String::new();
    for number in 1_u64.. {
        line.clear();
        let bytes = (&mut input).take(MAX_LINE_BYTES + 1).read_line(&mut line)?;
        if bytes == 0 {
            break;
        }
        let error = |message| invalid(format!("line {number}: {message}"));
        if bytes as u64 > MAX_LINE_BYTES {
            return Err(error("line exceeds 1024 bytes".to_owned()));
        }
        let parsed: Line = serde_json::from_str(&line).map_err(|err| error(err.to_string()))?;
        if !runtime.clock().advance_to(parsed.at_ms) {
            return Err(error("timestamp moved backwards".to_owned()));
        }
        let (event, update) = replay
            .apply(&mut runtime, parsed.event)
            .map_err(|err| error(err.to_string()))?;
        let pending = update.pending;
        let receipt = runtime.receipt().map(|receipt| {
            json!({
                "effect": receipt.id.0,
                "turn": receipt.turn.turn.0,
                "generation": receipt.turn.generation.0,
                "dispatched_at_ms": receipt.dispatched_at.0,
                "target": target_json(&receipt.target),
            })
        });
        writeln!(
            output,
            "{}",
            json!({
                "schema": 1,
                "event": event,
                "at_ms": update.at.0,
                "phase": update.phase.code(),
                "reason": update.reason.code(),
                "observation_age_ms": update.observation_age_ms,
                "observation_revision": runtime.observation().map(|item| item.revision().0),
                "pending": {
                    "observations": pending.observations,
                    "plans": pending.plans,
                    "approvals": pending.approvals,
                    "verifications": pending.verifications,
                },
                "cancel_at_ms": update.cancel_at.map(|time| time.0),
                "choices": runtime.choices().iter().map(target_json).collect::<Vec<_>>(),
                "receipt": receipt,
                "dispatches": replay.desktop.dispatches(),
            })
        )?;
    }
    output.flush()
}
