//! Portable session types. No I/O, wall clock, or platform handles.

macro_rules! identifier {
    ($($name:ident),+ $(,)?) => {$(
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(pub u64);
    )+};
}

identifier!(
    SessionId,
    TurnId,
    Generation,
    ObservationRevision,
    TargetId,
    WindowId,
    EffectId,
    MonoMillis,
);

impl MonoMillis {
    pub fn elapsed_since(self, earlier: Self) -> Option<u64> {
        self.0.checked_sub(earlier.0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TurnKey {
    pub session: SessionId,
    pub turn: TurnId,
    pub generation: Generation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlanKey {
    pub turn: TurnKey,
    pub revision: ObservationRevision,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TargetRef {
    pub id: TargetId,
    pub window: WindowId,
    pub revision: ObservationRevision,
    pub bounds: Bounds,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Report {
    pub id: TargetId,
    pub window: WindowId,
    pub bounds: Bounds,
    pub title: String,
}

pub const MAX_REPORTS: usize = 64;
pub const MAX_TITLE_BYTES: usize = 128;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Observation {
    revision: ObservationRevision,
    captured_at: MonoMillis,
    reports: Vec<Report>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvalidObservation {
    TooManyReports,
    InvalidTitle,
    EmptyBounds,
    DuplicateId,
}

impl Observation {
    pub fn new(
        revision: ObservationRevision,
        captured_at: MonoMillis,
        mut reports: Vec<Report>,
    ) -> Result<Self, InvalidObservation> {
        if reports.len() > MAX_REPORTS {
            return Err(InvalidObservation::TooManyReports);
        }
        for report in &mut reports {
            if report.title.trim().is_empty()
                || report.title.len() > MAX_TITLE_BYTES
                || report.title.chars().any(char::is_control)
            {
                return Err(InvalidObservation::InvalidTitle);
            }
            if report.bounds.width == 0 || report.bounds.height == 0 {
                return Err(InvalidObservation::EmptyBounds);
            }
            report.title.shrink_to_fit();
        }
        reports.sort_unstable_by_key(|report| report.id);
        if reports.windows(2).any(|pair| pair[0].id == pair[1].id) {
            return Err(InvalidObservation::DuplicateId);
        }
        reports.shrink_to_fit();
        Ok(Self {
            revision,
            captured_at,
            reports,
        })
    }

    pub fn revision(&self) -> ObservationRevision {
        self.revision
    }

    pub fn captured_at(&self) -> MonoMillis {
        self.captured_at
    }

    pub fn reports(&self) -> &[Report] {
        &self.reports
    }

    pub fn targets(&self, intent: &Intent) -> Vec<TargetRef> {
        self.reports
            .iter()
            .filter(|report| intent.includes(report))
            .map(|report| TargetRef {
                id: report.id,
                window: report.window,
                revision: self.revision,
                bounds: report.bounds,
            })
            .collect()
    }
}

/// A P00 request can only locate a report for highlighting.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Intent(ReportScope);

#[derive(Clone, Debug, Eq, PartialEq)]
enum ReportScope {
    Title(String),
    Selected(TargetId),
}

impl Intent {
    pub fn find_report(title: &str) -> Option<Self> {
        let title = title.trim();
        (!title.is_empty()
            && title.len() <= MAX_TITLE_BYTES
            && !title.chars().any(char::is_control))
        .then(|| Self(ReportScope::Title(title.to_owned())))
    }

    pub fn select_report(id: TargetId) -> Self {
        Self(ReportScope::Selected(id))
    }

    fn includes(&self, report: &Report) -> bool {
        match &self.0 {
            ReportScope::Title(title) => report.title.trim().eq_ignore_ascii_case(title),
            ReportScope::Selected(id) => report.id == *id,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActionProposal {
    pub key: PlanKey,
    pub targets: Vec<TargetRef>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EffectReceipt {
    pub id: EffectId,
    pub turn: TurnKey,
    pub target: TargetRef,
    pub dispatched_at: MonoMillis,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Verified(EffectReceipt),
    Canceled,
    Failed(Reason),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reason {
    Accepted,
    InvalidPhase,
    ObsoleteObservation,
    FutureObservation,
    NoObservation,
    StaleObservation,
    ObsoleteReply,
    OutOfScope,
    NoMatch,
    Ambiguous,
    InvalidSelection,
    StaleApproval,
    UserStop,
    TimedOut,
    DispatchRejected,
    VerificationMismatch,
    Verified,
}

impl Reason {
    pub fn code(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::InvalidPhase => "invalid_phase",
            Self::ObsoleteObservation => "obsolete_observation",
            Self::FutureObservation => "future_observation",
            Self::NoObservation => "no_observation",
            Self::StaleObservation => "stale_observation",
            Self::ObsoleteReply => "obsolete_reply",
            Self::OutOfScope => "out_of_scope",
            Self::NoMatch => "no_match",
            Self::Ambiguous => "ambiguous",
            Self::InvalidSelection => "invalid_selection",
            Self::StaleApproval => "stale_approval",
            Self::UserStop => "user_stop",
            Self::TimedOut => "timed_out",
            Self::DispatchRejected => "dispatch_rejected",
            Self::VerificationMismatch => "verification_mismatch",
            Self::Verified => "verified",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Idle,
    Listening,
    Resolving,
    AwaitingApproval,
    Acting,
    Verifying,
    Paused,
    Canceled,
    Failed,
}

impl Phase {
    pub fn allows(self, next: Self) -> bool {
        use Phase::*;
        matches!(
            (self, next),
            (Idle | Canceled | Failed, Listening)
                | (Listening | Paused, Resolving)
                | (Resolving, AwaitingApproval | Paused)
                | (AwaitingApproval, Acting)
                | (Acting, Verifying)
                | (Verifying, Idle)
                | (
                    Listening | Resolving | Paused | AwaitingApproval | Acting | Verifying,
                    Canceled | Failed
                )
        )
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Listening => "listening",
            Self::Resolving => "resolving",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Acting => "acting",
            Self::Verifying => "verifying",
            Self::Paused => "paused",
            Self::Canceled => "canceled",
            Self::Failed => "failed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(id: u64, title: &str) -> Report {
        Report {
            id: TargetId(id),
            window: WindowId(id),
            bounds: Bounds {
                x: -100,
                y: 0,
                width: 100,
                height: 40,
            },
            title: title.to_owned(),
        }
    }

    #[test]
    fn references_are_scoped_sorted_and_bound_to_revision() {
        let observation = Observation::new(
            ObservationRevision(3),
            MonoMillis(1),
            vec![
                report(8, "December report"),
                report(1, "December report"),
                report(2, "December report draft"),
            ],
        )
        .unwrap();
        let matches = observation.targets(&Intent::find_report(" december REPORT ").unwrap());
        assert_eq!(
            matches.iter().map(|target| target.id.0).collect::<Vec<_>>(),
            [1, 8]
        );
        assert!(
            matches
                .iter()
                .all(|target| target.revision == ObservationRevision(3))
        );
        assert_eq!(
            observation.targets(&Intent::select_report(TargetId(8))),
            matches[1..]
        );
    }

    #[test]
    fn rejects_ambiguous_ids_and_unsafe_titles() {
        assert_eq!(
            Observation::new(
                ObservationRevision(1),
                MonoMillis(0),
                vec![report(1, "a"), report(1, "b")]
            ),
            Err(InvalidObservation::DuplicateId)
        );
        assert_eq!(
            Observation::new(
                ObservationRevision(1),
                MonoMillis(0),
                vec![report(1, "\x1b[0m")]
            ),
            Err(InvalidObservation::InvalidTitle)
        );
    }

    #[test]
    fn cancel_cannot_transition_to_dispatch() {
        assert!(Phase::AwaitingApproval.allows(Phase::Acting));
        assert!(Phase::Resolving.allows(Phase::Canceled));
        assert!(!Phase::Canceled.allows(Phase::Acting));
        assert!(!Phase::Acting.allows(Phase::Idle));
    }
}
