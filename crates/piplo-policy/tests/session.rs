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
                controls: ReportControls::default(),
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
            Operation::ActivateElement(document) if self.state.opened != Some(document) => {
                self.state.opened = Some(document)
            }
            Operation::InsertText(note) if self.state.controls.note != Some(note) => {
                self.state.controls.note = Some(note)
            }
            Operation::Scroll(page) if self.state.controls.page != Some(page) => {
                self.state.controls.page = Some(page)
            }
            Operation::SelectRow(id) if self.state.controls.selected != Some(id) => {
                self.state.controls.selected = Some(id)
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
fn background_ax_rechecks_the_destination_and_consumes_delivery_once() {
    let now = Instant::now();
    let mut fixture = Fixture::new(now);
    fixture.apply = false;
    fixture.state.focused = false;
    let mut other = Fixture::new(now);
    other.state.scope.window.id += 1;
    let proposal = Proposal::december(&fixture.state, now);
    assert_eq!(
        Session::new(SCOPE, now).stage(proposal, &fixture.state, now),
        Err(Denial::Focus)
    );
    let mut session = Session::background_ax(SCOPE, now);
    let token = stage(&mut session, proposal, &fixture, now);
    let receipt = session.dispatch(token, &mut fixture, now).unwrap();
    assert_eq!(
        session.confirm_deferred(receipt, &other.state, now),
        Err(Denial::Scope)
    );
    fixture.state.authorized = false;
    assert_eq!(
        session.confirm_deferred(receipt, &fixture.state, now),
        Err(Denial::Permission)
    );
    fixture.state.authorized = true;
    assert_eq!(
        session.confirm_deferred(receipt, &fixture.state, now),
        Ok(())
    );
    assert_eq!(
        session.confirm_deferred(receipt, &fixture.state, now),
        Err(Denial::Approval)
    );
    fixture.apply(proposal.operation);
    assert_eq!(
        session.poll(&fixture, now),
        Progress::Verified {
            receipt,
            observed: proposal.expected,
            stopped: false
        }
    );
    assert_eq!(fixture.submissions, [(proposal.operation, receipt)]);
    assert_eq!(fixture.mutations, 1);
    assert_eq!(other.mutations, 0);
    assert!(other.submissions.is_empty());
}

#[test]
fn canceled_deferred_dispatch_never_mutates_even_with_a_late_reply() {
    let now = Instant::now();
    let mut fixture = Fixture::new(now);
    fixture.apply = false;
    let proposal = Proposal::december(&fixture.state, now);
    let mut session = Session::background_ax(SCOPE, now);
    let token = stage(&mut session, proposal, &fixture, now);
    let receipt = session.dispatch(token, &mut fixture, now).unwrap();
    assert_eq!(session.cancel(), Progress::InFlight(receipt));
    assert!(!session.acknowledge(SCOPE, receipt));
    assert_eq!(
        session.confirm_deferred(receipt, &fixture.state, now),
        Err(Denial::Canceled)
    );
    fixture.state.sampled = now + VERIFY_TIMEOUT;
    assert_eq!(
        session.poll(&fixture, fixture.state.sampled),
        Progress::Uncertain(receipt)
    );
    assert_eq!(fixture.mutations, 0);
    assert_eq!(fixture.submissions, [(proposal.operation, receipt)]);
}

#[test]
fn duplicate_delayed_ack_and_claimed_success_cannot_verify_or_enqueue_work() {
    let now = Instant::now();
    let mut fixture = Fixture::new(now);
    fixture.apply = false;
    let proposal = Proposal::december(&fixture.state, now);
    let mut session = Session::new(SCOPE, now);
    let token = stage(&mut session, proposal, &fixture, now);
    let receipt = session.dispatch(token, &mut fixture, now).unwrap();
    let later = now + Duration::from_millis(100);
    fixture.state.sampled = later;
    assert_eq!(session.poll(&fixture, later), Progress::InFlight(receipt));
    let mut wrong_scope = SCOPE;
    wrong_scope.generation += 1;
    assert!(!session.acknowledge(wrong_scope, receipt));
    assert!(session.acknowledge(SCOPE, receipt));
    assert!(!session.acknowledge(SCOPE, receipt));
    assert_eq!(session.poll(&fixture, later), Progress::InFlight(receipt));
    assert_eq!(
        session.dispatch(token, &mut fixture, later),
        Err(Denial::Busy)
    );
    fixture.state.authorized = false;
    assert_eq!(session.poll(&fixture, later), Progress::Uncertain(receipt));
    assert!(!session.acknowledge(SCOPE, receipt));
    assert_eq!(fixture.submissions, [(proposal.operation, receipt)]);
    assert_eq!(fixture.mutations, 0);
}

#[test]
fn blocks_risky_and_unknown_requests_and_revokes_the_previous_approval() {
    let now = Instant::now();
    let mut fixture = Fixture::new(now);
    for request in [
        Request::Blocked(BlockedCategory::Send),
        Request::Blocked(BlockedCategory::Payment),
        Request::Blocked(BlockedCategory::Destructive),
        Request::Blocked(BlockedCategory::Permissions),
        Request::Blocked(BlockedCategory::Credentials),
        Request::Unknown,
    ] {
        let mut session = Session::new(SCOPE, now);
        let token = stage(
            &mut session,
            Proposal::december(&fixture.state, now),
            &fixture,
            now,
        );
        let denial = match request {
            Request::Blocked(category) => Denial::Blocked(category),
            _ => Denial::Unsupported,
        };
        assert_eq!(
            session.stage_request(request, &fixture.state, now),
            Err(denial)
        );
        assert_eq!(
            session.dispatch(token, &mut fixture, now),
            Err(Denial::Approval)
        );
    }
    assert!(fixture.submissions.is_empty());
    assert_eq!(fixture.mutations, 0);
}

#[test]
fn each_additional_fixture_operation_has_a_typed_target_and_checked_postcondition() {
    let now = Instant::now();
    let note = FixtureNote::ReviewDecember;
    for (op, target, purpose, expected) in [
        (
            Operation::FocusWindow,
            Target::Window,
            Purpose::InspectFixture,
            Expected::Focused,
        ),
        (
            Operation::ReadState,
            Target::Window,
            Purpose::InspectFixture,
            Expected::StateRead,
        ),
        (
            Operation::InsertText(note),
            Target::Note,
            Purpose::EditFixtureNote,
            Expected::Note(note),
        ),
        (
            Operation::Scroll(ReportPage::Last),
            Target::ReportList,
            Purpose::BrowseReports,
            Expected::Page(ReportPage::Last),
        ),
        (
            Operation::SelectRow(LATEST),
            Target::Row(LATEST),
            Purpose::BrowseReports,
            Expected::Selected(LATEST),
        ),
    ] {
        let mut fixture = Fixture::new(now);
        let mut session = Session::new(SCOPE, now);
        let proposal = Proposal::new(&fixture.state, now, purpose, op, expected, Retry::Never);
        assert_eq!(proposal.operation.target(), target);
        let wrong = Proposal {
            expected: Expected::Document(LATEST),
            ..proposal
        };
        assert_eq!(
            session.stage(wrong, &fixture.state, now),
            Err(Denial::Unsupported)
        );
        if matches!(op, Operation::FocusWindow | Operation::ReadState) {
            assert_eq!(
                session.stage(proposal, &fixture.state, now),
                Ok(Staged::AlreadyObserved(expected))
            );
            assert_eq!(fixture.mutations, 0);
        } else {
            let token = stage(&mut session, proposal, &fixture, now);
            let receipt = session.dispatch(token, &mut fixture, now).unwrap();
            assert_eq!(
                session.poll(&fixture, now),
                Progress::Verified {
                    receipt,
                    observed: expected,
                    stopped: false
                }
            );
            assert_eq!(
                session.dispatch(token, &mut fixture, now),
                Err(Denial::Approval)
            );
            assert_eq!(session.poll(&fixture, now), Progress::Idle);
            assert_eq!(fixture.submissions, [(op, receipt)]);
            assert_eq!(fixture.mutations, 1);
        }
    }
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

#[test]
fn reorders_between_steps_and_verifies_exact_document_without_an_ack() {
    let now = Instant::now();
    let mut fixture = Fixture::new(now);
    let mut session = Session::new(SCOPE, now);
    let filter = stage(
        &mut session,
        Proposal::december(&fixture.state, now),
        &fixture,
        now,
    );
    let receipt = session.dispatch(filter, &mut fixture, now).unwrap();
    assert_eq!(
        session.dispatch(filter, &mut fixture, now),
        Err(Denial::Busy)
    );
    assert_eq!(
        session.poll(&fixture, now),
        Progress::Verified {
            receipt,
            observed: Expected::Filter(Filter::December),
            stopped: false,
        }
    );
    fixture.state.rows.reverse();
    fixture.state.revision += 1;
    let open = stage(
        &mut session,
        Proposal::latest(&fixture.state, now).unwrap(),
        &fixture,
        now,
    );
    let receipt = session.dispatch(open, &mut fixture, now).unwrap();
    assert_eq!(
        session.poll(&fixture, now),
        Progress::Verified {
            receipt,
            observed: Expected::Document(LATEST),
            stopped: false,
        }
    );
    assert_eq!(session.poll(&fixture, now), Progress::Idle);
    assert_eq!(
        session.dispatch(open, &mut fixture, now),
        Err(Denial::Approval)
    );
    assert_eq!(fixture.mutations, 2);
    assert_eq!(fixture.submissions.len(), 2);
}

#[test]
fn delayed_state_without_ack_can_reconcile_but_user_takeover_cannot() {
    let now = Instant::now();
    for takeover in [false, true] {
        let mut fixture = Fixture::new(now);
        fixture.apply = false;
        let mut session = Session::new(SCOPE, now);
        let token = stage(
            &mut session,
            Proposal::december(&fixture.state, now),
            &fixture,
            now,
        );
        let receipt = session.dispatch(token, &mut fixture, now).unwrap();
        assert_eq!(session.poll(&fixture, now), Progress::InFlight(receipt));
        let later = now + Duration::from_millis(100);
        fixture.apply(Operation::SetFilter(Filter::December));
        fixture.state.sampled = later;
        if takeover {
            fixture.state.user_epoch += 1;
        }
        let result = session.poll(&fixture, later);
        if takeover {
            assert_eq!(result, Progress::Uncertain(receipt));
            assert_eq!(
                session.stage(
                    Proposal::december(&fixture.state, later),
                    &fixture.state,
                    later
                ),
                Err(Denial::Canceled)
            );
        } else {
            assert_eq!(
                result,
                Progress::Verified {
                    receipt,
                    observed: Expected::Filter(Filter::December),
                    stopped: false
                }
            );
        }
        assert_eq!(fixture.submissions.len(), 1);
    }
}

#[test]
fn lying_success_retries_only_the_idempotent_filter_once() {
    let now = Instant::now();
    let mut fixture = Fixture::new(now);
    fixture.apply = false;
    let mut session = Session::new(SCOPE, now);
    let token = stage(
        &mut session,
        Proposal::december(&fixture.state, now),
        &fixture,
        now,
    );
    let receipt = session.dispatch(token, &mut fixture, now).unwrap();
    let later = now + VERIFY_TIMEOUT;
    fixture.state.sampled = later;
    assert_eq!(
        session.poll(&fixture, later),
        Progress::RetryAvailable(receipt)
    );
    let token = stage(
        &mut session,
        Proposal::december(&fixture.state, later),
        &fixture,
        later,
    );
    let receipt = session.dispatch(token, &mut fixture, later).unwrap();
    fixture.state.sampled = later + VERIFY_TIMEOUT;
    assert_eq!(
        session.poll(&fixture, fixture.state.sampled),
        Progress::Uncertain(receipt)
    );
    assert_eq!(fixture.mutations, 0);
    assert_eq!(fixture.submissions.len(), 2);
}

#[test]
fn open_never_retries_and_wrong_document_is_not_success() {
    let now = Instant::now();
    let mut fixture = Fixture::new(now);
    fixture.state.filter = Filter::December;
    let mut session = Session::new(SCOPE, now);
    assert_eq!(
        session.stage(Proposal::december(&fixture.state, now), &fixture.state, now),
        Ok(Staged::AlreadyObserved(Expected::Filter(Filter::December)))
    );
    fixture.apply = false;
    let token = stage(
        &mut session,
        Proposal::latest(&fixture.state, now).unwrap(),
        &fixture,
        now,
    );
    let receipt = session.dispatch(token, &mut fixture, now).unwrap();
    fixture.apply(Operation::ActivateElement(DocumentId(10)));
    let later = now + VERIFY_TIMEOUT;
    fixture.state.sampled = later;
    assert_eq!(session.poll(&fixture, later), Progress::Uncertain(receipt));
    assert_eq!(fixture.submissions.len(), 1);
}

#[test]
fn undo_only_restores_captured_filter_when_user_has_not_edited() {
    let now = Instant::now();
    for edited in [true, false] {
        let mut fixture = Fixture::new(now);
        let mut session = Session::new(SCOPE, now);
        let token = stage(
            &mut session,
            Proposal::december(&fixture.state, now),
            &fixture,
            now,
        );
        session.dispatch(token, &mut fixture, now).unwrap();
        assert!(matches!(
            session.poll(&fixture, now),
            Progress::Verified { .. }
        ));
        if edited {
            fixture.state.user_epoch += 1;
        }
        let undo = session.undo_proposal(&fixture.state, now);
        if edited {
            assert_eq!(undo, Err(Denial::Unsupported));
            assert_eq!(fixture.mutations, 1);
        } else {
            let token = stage(&mut session, undo.unwrap(), &fixture, now);
            let receipt = session.dispatch(token, &mut fixture, now).unwrap();
            assert_eq!(
                session.poll(&fixture, now),
                Progress::Verified {
                    receipt,
                    observed: Expected::Filter(Filter::All),
                    stopped: false,
                }
            );
            assert_eq!(fixture.mutations, 2);
            assert_eq!(
                session.undo_proposal(&fixture.state, now),
                Err(Denial::Unsupported)
            );
        }
    }
}
