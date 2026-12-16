use piplo_core::{
    Bounds, EffectReceipt, Intent, MonoMillis, Observation, ObservationRevision, Outcome, Phase,
    Reason, Report, SessionId, TargetId, WindowId,
};
use piplo_runtime::{
    Clock, DispatchRejected, HighlightSink, RESOLVE_TIMEOUT_MS, Runtime, VERIFY_TIMEOUT_MS,
};
use std::cell::Cell;

#[derive(Default)]
struct TestClock(Cell<u64>);

impl Clock for TestClock {
    fn now(&self) -> MonoMillis {
        MonoMillis(self.0.get())
    }
}

#[derive(Default)]
struct Sink(Vec<EffectReceipt>);

impl HighlightSink for Sink {
    fn try_highlight(&mut self, receipt: EffectReceipt) -> Result<(), DispatchRejected> {
        self.0.push(receipt);
        Ok(())
    }
}

fn snapshot(revision: u64, at: u64, ids: &[u64]) -> Observation {
    Observation::new(
        ObservationRevision(revision),
        MonoMillis(at),
        ids.iter()
            .map(|&id| Report {
                id: TargetId(id),
                window: WindowId(id),
                bounds: Bounds {
                    x: revision as i32,
                    y: 0,
                    width: 50,
                    height: 30,
                },
                title: String::from("December report"),
            })
            .collect(),
    )
    .unwrap()
}

fn start(ids: &[u64]) -> Runtime<TestClock> {
    let mut runtime = Runtime::new(SessionId(7), TestClock::default());
    runtime.observe(snapshot(1, 0, ids));
    runtime.begin();
    assert_eq!(
        runtime
            .submit(Intent::find_report("December report").unwrap())
            .phase,
        Phase::Resolving
    );
    runtime
}

fn resolve(runtime: &mut Runtime<TestClock>) -> Reason {
    let proposal = runtime.take_plan().1.unwrap().resolve();
    runtime.receive_plan(proposal).reason
}

#[test]
fn verifies_independently_and_ignores_duplicate_plan_approval_and_verification() {
    let mut runtime = start(&[1]);
    let mut sink = Sink::default();
    let proposal = runtime.take_plan().1.unwrap().resolve();
    assert_eq!(
        runtime.receive_plan(proposal.clone()).phase,
        Phase::AwaitingApproval
    );
    assert_eq!(runtime.receive_plan(proposal).reason, Reason::ObsoleteReply);
    let approval = runtime.approval().unwrap();
    assert_eq!(runtime.approve(approval, &mut sink).phase, Phase::Verifying);
    assert_eq!(runtime.outcome(), None);
    let receipt = runtime.receipt().unwrap();
    assert_eq!(
        runtime.approve(approval, &mut sink).reason,
        Reason::StaleApproval
    );
    assert_eq!(sink.0, [receipt]);
    assert_eq!(
        runtime.verify(receipt, Some(sink.0[0].target)).reason,
        Reason::Verified
    );
    assert_eq!(runtime.outcome(), Some(Outcome::Verified(receipt)));
    assert_eq!(runtime.verify(receipt, None).reason, Reason::ObsoleteReply);
}

#[test]
fn clarifies_duplicates_and_checks_choice_authority() {
    let mut runtime = start(&[1, 2]);
    assert_eq!(resolve(&mut runtime), Reason::Ambiguous);
    assert_eq!(runtime.phase(), Phase::Paused);
    assert!(runtime.approval().is_none());
    let key = runtime.clarification_key().unwrap();
    assert_eq!(
        runtime.choose(key, TargetId(3)).reason,
        Reason::InvalidSelection
    );
    assert_eq!(runtime.choose(key, TargetId(2)).phase, Phase::Resolving);
    assert_eq!(resolve(&mut runtime), Reason::Accepted);
    assert_eq!(runtime.approval().unwrap().target.id, TargetId(2));
}

#[test]
fn rejects_a_planner_that_omits_a_duplicate() {
    let mut runtime = start(&[1, 2]);
    let mut proposal = runtime.take_plan().1.unwrap().resolve();
    proposal.targets.pop();
    assert_eq!(runtime.receive_plan(proposal).reason, Reason::OutOfScope);
    assert!(runtime.approval().is_none());
}

#[test]
fn cancel_drops_pending_work_and_rejects_replies_and_tokens_from_earlier_turns() {
    let mut runtime = start(&[1]);
    let mut sink = Sink::default();
    let delayed = runtime.take_plan().1.unwrap();
    runtime.clock().0.set(5);
    let stop = runtime.cancel();
    assert_eq!(stop.cancel_at, Some(MonoMillis(5)));
    assert_eq!(stop.pending.plans, 0);
    assert_eq!(runtime.outcome(), Some(Outcome::Canceled));
    assert_eq!(
        runtime.receive_plan(delayed.resolve()).reason,
        Reason::ObsoleteReply
    );
    assert!(runtime.take_plan().1.is_none());
    assert!(sink.0.is_empty());

    runtime.begin();
    runtime.submit(Intent::select_report(TargetId(1)));
    resolve(&mut runtime);
    let stopped_approval = runtime.approval().unwrap();
    runtime.cancel();
    runtime.begin();
    runtime.submit(Intent::select_report(TargetId(1)));
    resolve(&mut runtime);
    assert_eq!(
        runtime.approve(stopped_approval, &mut sink).reason,
        Reason::StaleApproval
    );
    assert_eq!(runtime.phase(), Phase::AwaitingApproval);
    assert!(sink.0.is_empty());
}

#[test]
fn observation_replacement_replans_and_movement_invalidates_approval() {
    let mut runtime = start(&[1]);
    let mut sink = Sink::default();
    let old = runtime.take_plan().1.unwrap();
    assert_eq!(
        runtime.observe(snapshot(2, 1, &[1])).reason,
        Reason::FutureObservation
    );
    runtime.clock().0.set(1);
    runtime.observe(snapshot(2, 1, &[1]));
    assert_eq!(
        runtime.observe(snapshot(1, 1, &[1])).reason,
        Reason::ObsoleteObservation
    );
    assert_eq!(
        runtime.receive_plan(old.resolve()).reason,
        Reason::ObsoleteReply
    );
    resolve(&mut runtime);
    let approval = runtime.approval().unwrap();
    assert_eq!(approval.target.bounds.x, 2);
    runtime.observe(snapshot(3, 1, &[1]));
    assert_eq!(
        runtime.approve(approval, &mut sink).reason,
        Reason::StaleApproval
    );
    assert!(sink.0.is_empty());
}

#[test]
fn timeouts_and_no_observed_change_do_not_claim_completion() {
    let mut runtime = start(&[1]);
    let old = runtime.take_plan().1.unwrap();
    runtime.clock().0.set(RESOLVE_TIMEOUT_MS);
    assert_eq!(runtime.receive_plan(old.resolve()).reason, Reason::TimedOut);
    runtime.observe(snapshot(2, RESOLVE_TIMEOUT_MS, &[1]));
    runtime.begin();
    runtime.submit(Intent::select_report(TargetId(1)));
    resolve(&mut runtime);
    runtime.approve(runtime.approval().unwrap(), &mut Sink::default());
    let receipt = runtime.receipt().unwrap();
    assert_eq!(
        runtime.verify(receipt, None).reason,
        Reason::VerificationMismatch
    );
    assert_eq!(runtime.receipt(), Some(receipt));

    runtime.begin();
    runtime.submit(Intent::select_report(TargetId(1)));
    resolve(&mut runtime);
    runtime.approve(runtime.approval().unwrap(), &mut Sink::default());
    runtime
        .clock()
        .0
        .set(RESOLVE_TIMEOUT_MS + VERIFY_TIMEOUT_MS);
    assert_eq!(runtime.tick().reason, Reason::TimedOut);
    assert_eq!(runtime.outcome(), Some(Outcome::Failed(Reason::TimedOut)));
}
