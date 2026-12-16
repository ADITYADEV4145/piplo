use piplo_actions::*;
use piplo_perception::{Scope, Window};
use piplo_policy::*;
use std::time::{Duration, Instant};

const SCOPE: Scope = Scope {
    window: Window {
        pid: 100,
        process_started: 200,
        id: 300,
    },
    generation: 1,
};
const LATEST: DocumentId = DocumentId(12);

struct Fixture {
    state: Snapshot,
    submissions: Vec<(Operation, Receipt)>,
    mutations: usize,
    apply: bool,
}

impl Fixture {
    fn new(now: Instant) -> Self {
        Self {
            state: Snapshot {
                scope: SCOPE,
                revision: 1,
                sampled: now,
                authorized: true,
                focused: true,
                user_epoch: 1,
                filter_enabled: true,
                filter: Filter::All,
                opened: None,
                rows: vec![
                    Row {
                        document: LATEST,
                        december: true,
                        draft_rank: Some(20),
                        enabled: true,
                    },
                    Row {
                        document: DocumentId(10),
                        december: true,
                        draft_rank: Some(10),
                        enabled: true,
                    },
                    Row {
                        document: DocumentId(11),
                        december: false,
                        draft_rank: Some(30),
                        enabled: true,
                    },
                ],
            },
            submissions: Vec::new(),
            mutations: 0,
            apply: true,
        }
    }

    fn apply(&mut self, operation: Operation) {
        match operation {
            Operation::SetFilter(filter) if self.state.filter != filter => {
                self.state.filter = filter
            }
            Operation::OpenDraft(document) if self.state.opened != Some(document) => {
                self.state.opened = Some(document)
            }
            _ => return,
        }
        self.mutations += 1;
        self.state.revision += 1;
    }
}

impl FixtureCapability for Fixture {
    fn read_state(&self) -> Snapshot {
        self.state.clone()
    }

    fn submit(&mut self, operation: Operation, receipt: Receipt) -> Submission {
        self.submissions.push((operation, receipt));
        if self.apply {
            self.apply(operation);
        }
        Submission::Submitted
    }
}

fn stage(session: &mut Session, proposal: Proposal, fixture: &Fixture, now: Instant) -> Approval {
    assert_eq!(
        session.stage(proposal, &fixture.state, now),
        Ok(Staged::Approve)
    );
    session.approve(proposal, now).unwrap()
}

#[test]
fn admission_rechecks_scope_generation_revision_focus_permission_enabled_and_age() {
    let now = Instant::now();
    type Case = (fn(&mut Snapshot), Denial);
    let cases: [Case; 8] = [
        (|s| s.scope.generation += 1, Denial::Scope),
        (|s| s.scope.window.id += 1, Denial::Scope),
        (|s| s.scope.window.process_started += 1, Denial::Scope),
        (|s| s.revision += 1, Denial::Stale),
        (|s| s.focused = false, Denial::Focus),
        (|s| s.authorized = false, Denial::Permission),
        (|s| s.filter_enabled = false, Denial::Disabled),
        (
            |s| s.sampled -= MAX_AGE + Duration::from_millis(1),
            Denial::Stale,
        ),
    ];
    for (change, expected) in cases {
        let mut fixture = Fixture::new(now);
        let mut session = Session::new(SCOPE, now);
        let token = stage(
            &mut session,
            Proposal::december(&fixture.state, now),
            &fixture,
            now,
        );
        change(&mut fixture.state);
        assert_eq!(session.dispatch(token, &mut fixture, now), Err(expected));
        assert!(fixture.submissions.is_empty());
    }
}

#[test]
fn approval_binds_exact_proposal_payload_target_and_lifetime() {
    let now = Instant::now();
    let mut fixture = Fixture::new(now);
    let mut session = Session::new(SCOPE, now);
    let original = Proposal::december(&fixture.state, now);
    let token = stage(&mut session, original, &fixture, now);
    let forged = Proposal {
        operation: Operation::SetFilter(Filter::All),
        ..original
    };
    assert_eq!(session.approve(forged, now), Err(Denial::Approval));
    assert_eq!(
        session.dispatch(token, &mut fixture, now),
        Err(Denial::Approval)
    );
    assert_eq!(
        session.stage(forged, &fixture.state, now),
        Err(Denial::Unsupported)
    );
    let token = stage(&mut session, original, &fixture, now);
    fixture.state.sampled = original.expires;
    assert_eq!(
        session.dispatch(token, &mut fixture, original.expires),
        Err(Denial::Expired)
    );
    assert!(fixture.submissions.is_empty());
}

#[test]
fn cancel_before_stage_after_stage_after_approval_and_after_dispatch() {
    let now = Instant::now();
    for boundary in 0..4 {
        let mut fixture = Fixture::new(now);
        let mut session = Session::new(SCOPE, now);
        let proposal = Proposal::december(&fixture.state, now);
        if boundary == 0 {
            session.cancel();
        }
        let staged = session.stage(proposal, &fixture.state, now);
        if boundary == 1 {
            session.cancel();
        }
        let approval = session.approve(proposal, now);
        if boundary == 2 {
            session.cancel();
        }
        let receipt = approval.and_then(|token| session.dispatch(token, &mut fixture, now));
        if boundary == 3 {
            let receipt = receipt.unwrap();
            assert_eq!(session.cancel(), Progress::InFlight(receipt));
            assert_eq!(
                session.poll(&fixture, now),
                Progress::Verified {
                    receipt,
                    observed: Expected::Filter(Filter::December),
                    stopped: true,
                }
            );
            assert_eq!(fixture.mutations, 1);
        } else {
            assert!(staged.is_err() || receipt.is_err());
            assert!(fixture.submissions.is_empty());
        }
        assert_eq!(
            session.stage(proposal, &fixture.state, now),
            Err(Denial::Canceled)
        );
    }
}
