//! Synthetic desktop and reproducible P00 evidence.

pub mod benchmark;
pub mod replay;

use piplo_core::{
    Bounds, EffectReceipt, Intent, MonoMillis, Observation, ObservationRevision, Report, TargetId,
    TargetRef, WindowId,
};
use piplo_runtime::{Clock, DispatchRejected, HighlightSink};
use serde::Deserialize;
use std::cell::Cell;

pub const DEMO_TITLE: &str = "December report";

#[derive(Default)]
pub struct VirtualClock(Cell<u64>);

impl VirtualClock {
    pub fn advance_to(&self, milliseconds: u64) -> bool {
        if milliseconds < self.0.get() {
            return false;
        }
        self.0.set(milliseconds);
        true
    }
}

impl Clock for VirtualClock {
    fn now(&self) -> MonoMillis {
        MonoMillis(self.0.get())
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    Initial,
    Moved,
    Duplicate,
}

pub fn snapshot(layout: Layout, revision: u64, at: MonoMillis) -> Observation {
    let report = |target, window, title: &str, x, y| Report {
        id: TargetId(target),
        window: WindowId(window),
        title: title.to_owned(),
        bounds: Bounds {
            x,
            y,
            width: 280,
            height: 42,
        },
    };
    let moved = matches!(layout, Layout::Moved | Layout::Duplicate);
    let mut reports = vec![
        report(1, 10, DEMO_TITLE, if moved { 520 } else { 80 }, 100),
        report(
            2,
            10,
            "December report draft",
            if moved { 520 } else { 80 },
            156,
        ),
        report(3, 30, "November report", 400, 250),
    ];
    if matches!(layout, Layout::Duplicate) {
        reports.push(report(4, 40, DEMO_TITLE, 720, 260));
    }
    Observation::new(ObservationRevision(revision), at, reports).expect("valid synthetic snapshot")
}

/// Models only the highlight in an isolated synthetic desktop.
#[derive(Default)]
pub struct FakeDesktop {
    snapshot: Option<Observation>,
    highlight: Option<TargetRef>,
    dispatches: u64,
}

impl FakeDesktop {
    pub fn replace(&mut self, observation: Observation) {
        self.snapshot = Some(observation);
        self.clear_highlight();
    }

    pub fn clear_highlight(&mut self) {
        self.highlight = None;
    }

    pub fn highlighted(&self) -> Option<TargetRef> {
        self.highlight
    }

    pub fn dispatches(&self) -> u64 {
        self.dispatches
    }
}

impl HighlightSink for FakeDesktop {
    fn try_highlight(&mut self, receipt: EffectReceipt) -> Result<(), DispatchRejected> {
        let observation = self.snapshot.as_ref().ok_or(DispatchRejected)?;
        let actual = observation.targets(&Intent::select_report(receipt.target.id));
        if actual.as_slice() != [receipt.target] {
            return Err(DispatchRejected);
        }
        self.highlight = actual.first().copied();
        self.dispatches += 1;
        Ok(())
    }
}
