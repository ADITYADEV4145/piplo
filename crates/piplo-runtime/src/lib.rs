//! Single-owner deterministic session reducer. Worker jobs never carry dispatch authority.

use piplo_core::{
    ActionProposal, EffectId, EffectReceipt, Generation, Intent, MonoMillis, Observation, Outcome,
    Phase, PlanKey, Reason, SessionId, TargetId, TargetRef, TurnId, TurnKey,
};
use std::time::Instant;

pub const MAX_OBSERVATION_AGE_MS: u64 = 1_000;
pub const RESOLVE_TIMEOUT_MS: u64 = 5_000;
pub const VERIFY_TIMEOUT_MS: u64 = 1_000;

pub trait Clock {
    fn now(&self) -> MonoMillis;
}

pub struct SystemClock(Instant);

impl Default for SystemClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Clock for SystemClock {
    fn now(&self) -> MonoMillis {
        MonoMillis(u64::try_from(self.0.elapsed().as_millis()).unwrap_or(u64::MAX))
    }
}

#[derive(Debug)]
pub struct PlanJob {
    key: PlanKey,
    intent: Intent,
    observation: Observation,
}

impl PlanJob {
    pub fn resolve(self) -> ActionProposal {
        ActionProposal {
            key: self.key,
            targets: self.observation.targets(&self.intent),
        }
    }
}

/// Presented by the UI after preview. All fields are rechecked at dispatch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Approval {
    pub key: PlanKey,
    pub target: TargetRef,
}

/// Admission to the local highlight sink. Must not block or wait for a worker.
pub trait HighlightSink {
    fn try_highlight(&mut self, receipt: EffectReceipt) -> Result<(), DispatchRejected>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DispatchRejected;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PendingCounts {
    pub observations: u8,
    pub plans: u8,
    pub approvals: u8,
    pub verifications: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Update {
    pub at: MonoMillis,
    pub phase: Phase,
    pub reason: Reason,
    pub observation_age_ms: Option<u64>,
    pub pending: PendingCounts,
    pub cancel_at: Option<MonoMillis>,
}

pub struct Runtime<C> {
    clock: C,
    turn: TurnKey,
    phase: Phase,
    observation: Option<Observation>,
    intent: Option<Intent>,
    in_flight: Option<PlanKey>,
    proposal: Option<ActionProposal>,
    deadline: Option<(MonoMillis, u64)>,
    receipt: Option<EffectReceipt>,
    outcome: Option<Outcome>,
    cancel_at: Option<MonoMillis>,
}

impl<C: Clock> Runtime<C> {
    pub fn new(session: SessionId, clock: C) -> Self {
        Self {
            clock,
            turn: TurnKey {
                session,
                turn: TurnId(0),
                generation: Generation(0),
            },
            phase: Phase::Idle,
            observation: None,
            intent: None,
            in_flight: None,
            proposal: None,
            deadline: None,
            receipt: None,
            outcome: None,
            cancel_at: None,
        }
    }

    pub fn clock(&self) -> &C {
        &self.clock
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn observation(&self) -> Option<&Observation> {
        self.observation.as_ref()
    }

    pub fn choices(&self) -> &[TargetRef] {
        self.proposal
            .as_ref()
            .map_or(&[], |proposal| &proposal.targets)
    }

    pub fn approval(&self) -> Option<Approval> {
        if self.phase != Phase::AwaitingApproval {
            return None;
        }
        let proposal = self.proposal.as_ref()?;
        Some(Approval {
            key: proposal.key,
            target: proposal.targets[0],
        })
    }

    pub fn receipt(&self) -> Option<EffectReceipt> {
        self.receipt
    }

    pub fn outcome(&self) -> Option<Outcome> {
        self.outcome
    }

    pub fn begin(&mut self) -> Update {
        let now = self.clock.now();
        if !self.phase.allows(Phase::Listening) {
            return self.trace(now, Reason::InvalidPhase);
        }
        self.turn.turn.0 = self.turn.turn.0.checked_add(1).expect("turn IDs exhausted");
        self.invalidate_generation();
        self.receipt = None;
        self.outcome = None;
        self.cancel_at = None;
        self.transition(Phase::Listening);
        self.trace(now, Reason::Accepted)
    }

    pub fn observe(&mut self, observation: Observation) -> Update {
        let now = self.clock.now();
        let reason = if observation.captured_at() > now {
            Reason::FutureObservation
        } else if self.observation.as_ref().is_some_and(|current| {
            observation.revision() <= current.revision()
                || observation.captured_at() < current.captured_at()
        }) {
            Reason::ObsoleteObservation
        } else {
            self.observation = Some(observation);
            Reason::Accepted
        };
        self.trace(now, reason)
    }

    pub fn submit(&mut self, intent: Intent) -> Update {
        let now = self.clock.now();
        if self.phase != Phase::Listening {
            return self.trace(now, Reason::InvalidPhase);
        }
        self.start_resolution(now, intent)
    }

    pub fn choose(&mut self, key: PlanKey, target: TargetId) -> Update {
        let now = self.clock.now();
        if self.expire(now) {
            return self.trace(now, Reason::TimedOut);
        }
        if self.phase != Phase::Paused {
            return self.trace(now, Reason::InvalidPhase);
        }
        let Some(proposal) = &self.proposal else {
            return self.trace(now, Reason::InvalidSelection);
        };
        if proposal.key != key || !proposal.targets.iter().any(|choice| choice.id == target) {
            return self.trace(now, Reason::InvalidSelection);
        }
        if self.latest(key, now).is_err() {
            return self.fail(now, Reason::StaleApproval);
        }
        self.invalidate_generation();
        self.start_resolution(now, Intent::select_report(target))
    }

    pub fn take_plan(&mut self) -> (Update, Option<PlanJob>) {
        let now = self.clock.now();
        if self.expire(now) {
            return (self.trace(now, Reason::TimedOut), None);
        }
        if self.phase != Phase::Resolving || self.in_flight.is_some() {
            return (self.trace(now, Reason::InvalidPhase), None);
        }
        let observation = match self.fresh_observation(now) {
            Ok(observation) => observation.clone(),
            Err(reason) => return (self.fail(now, reason), None),
        };
        let key = PlanKey {
            turn: self.turn,
            revision: observation.revision(),
        };
        let job = PlanJob {
            key,
            intent: self
                .intent
                .as_ref()
                .expect("resolving requires intent")
                .clone(),
            observation,
        };
        self.in_flight = Some(key);
        (self.trace(now, Reason::Accepted), Some(job))
    }

    pub fn receive_plan(&mut self, proposal: ActionProposal) -> Update {
        let now = self.clock.now();
        if self.phase != Phase::Resolving || self.in_flight != Some(proposal.key) {
            return self.trace(now, Reason::ObsoleteReply);
        }
        if self.expire(now) {
            return self.trace(now, Reason::TimedOut);
        }
        self.in_flight = None;
        let observation = match self.latest(proposal.key, now) {
            Ok(observation) => observation,
            Err(Reason::ObsoleteReply) => {
                // The worker is free again. Its next poll picks up the newest snapshot.
                return self.trace(now, Reason::ObsoleteReply);
            }
            Err(reason) => return self.fail(now, reason),
        };
        let expected =
            observation.targets(self.intent.as_ref().expect("resolving requires intent"));
        if proposal.targets != expected {
            return self.fail(now, Reason::OutOfScope);
        }
        match expected.len() {
            0 => self.fail(now, Reason::NoMatch),
            1 => {
                self.proposal = Some(ActionProposal {
                    key: proposal.key,
                    targets: expected,
                });
                self.transition(Phase::AwaitingApproval);
                self.trace(now, Reason::Accepted)
            }
            _ => {
                self.proposal = Some(ActionProposal {
                    key: proposal.key,
                    targets: expected,
                });
                self.transition(Phase::Paused);
                self.trace(now, Reason::Ambiguous)
            }
        }
    }

    pub fn clarification_key(&self) -> Option<PlanKey> {
        (self.phase == Phase::Paused).then_some(self.proposal.as_ref()?.key)
    }

    pub fn approve(&mut self, approval: Approval, sink: &mut impl HighlightSink) -> Update {
        let now = self.clock.now();
        if self.approval() != Some(approval) {
            return self.trace(now, Reason::StaleApproval);
        }
        if self.expire(now) {
            return self.trace(now, Reason::TimedOut);
        }
        let Ok(observation) = self.latest(approval.key, now) else {
            return self.fail(now, Reason::StaleApproval);
        };
        let scoped = observation.targets(self.intent.as_ref().expect("approval requires intent"));
        if scoped.as_slice() != [approval.target] {
            return self.fail(now, Reason::OutOfScope);
        }

        self.transition(Phase::Acting);
        self.proposal = None;
        let receipt = EffectReceipt {
            id: EffectId(self.turn.turn.0),
            turn: self.turn,
            target: approval.target,
            dispatched_at: now,
        };
        if sink.try_highlight(receipt).is_err() {
            return self.fail(now, Reason::DispatchRejected);
        }
        self.receipt = Some(receipt);
        self.deadline = Some((now, VERIFY_TIMEOUT_MS));
        self.transition(Phase::Verifying);
        self.trace(now, Reason::Accepted)
    }

    pub fn verify(&mut self, receipt: EffectReceipt, highlighted: Option<TargetRef>) -> Update {
        let now = self.clock.now();
        if self.phase != Phase::Verifying || self.receipt != Some(receipt) {
            return self.trace(now, Reason::ObsoleteReply);
        }
        if self.expire(now) {
            return self.trace(now, Reason::TimedOut);
        }
        let key = PlanKey {
            turn: receipt.turn,
            revision: receipt.target.revision,
        };
        if highlighted != Some(receipt.target) || self.latest(key, now).is_err() {
            return self.fail(now, Reason::VerificationMismatch);
        }
        self.clear_pending();
        self.outcome = Some(Outcome::Verified(receipt));
        self.transition(Phase::Idle);
        self.trace(now, Reason::Verified)
    }

    pub fn tick(&mut self) -> Update {
        let now = self.clock.now();
        let expired = self.expire(now);
        self.trace(
            now,
            if expired {
                Reason::TimedOut
            } else {
                Reason::Accepted
            },
        )
    }

    pub fn cancel(&mut self) -> Update {
        let now = self.clock.now();
        if self.phase.allows(Phase::Canceled) {
            self.invalidate_generation();
            self.cancel_at = Some(now);
            self.outcome = Some(Outcome::Canceled);
            self.transition(Phase::Canceled);
        }
        self.trace(now, Reason::UserStop)
    }

    fn start_resolution(&mut self, now: MonoMillis, intent: Intent) -> Update {
        if let Err(reason) = self.fresh_observation(now) {
            return self.fail(now, reason);
        }
        self.intent = Some(intent);
        self.deadline = Some((now, RESOLVE_TIMEOUT_MS));
        self.transition(Phase::Resolving);
        self.trace(now, Reason::Accepted)
    }

    fn latest(&self, key: PlanKey, now: MonoMillis) -> Result<&Observation, Reason> {
        let observation = self.fresh_observation(now)?;
        if key.turn != self.turn || observation.revision() != key.revision {
            return Err(Reason::ObsoleteReply);
        }
        Ok(observation)
    }

    fn fresh_observation(&self, now: MonoMillis) -> Result<&Observation, Reason> {
        let observation = self.observation.as_ref().ok_or(Reason::NoObservation)?;
        match now.elapsed_since(observation.captured_at()) {
            Some(age) if age <= MAX_OBSERVATION_AGE_MS => Ok(observation),
            _ => Err(Reason::StaleObservation),
        }
    }

    fn expire(&mut self, now: MonoMillis) -> bool {
        if self.deadline.is_some_and(|(start, limit)| {
            now.elapsed_since(start)
                .is_some_and(|elapsed| elapsed >= limit)
        }) {
            self.fail(now, Reason::TimedOut);
            true
        } else {
            false
        }
    }

    fn transition(&mut self, next: Phase) {
        assert!(self.phase.allows(next), "illegal phase transition");
        self.phase = next;
    }

    fn clear_pending(&mut self) {
        self.intent = None;
        self.in_flight = None;
        self.proposal = None;
        self.deadline = None;
    }

    fn invalidate_generation(&mut self) {
        self.turn.generation.0 = self
            .turn
            .generation
            .0
            .checked_add(1)
            .expect("generations exhausted");
        self.clear_pending();
    }

    fn fail(&mut self, now: MonoMillis, reason: Reason) -> Update {
        self.clear_pending();
        self.outcome = Some(Outcome::Failed(reason));
        self.transition(Phase::Failed);
        self.trace(now, reason)
    }

    fn trace(&self, at: MonoMillis, reason: Reason) -> Update {
        Update {
            at,
            phase: self.phase,
            reason,
            observation_age_ms: self
                .observation
                .as_ref()
                .and_then(|observation| at.elapsed_since(observation.captured_at())),
            pending: PendingCounts {
                observations: u8::from(self.observation.is_some()),
                plans: u8::from(self.phase == Phase::Resolving),
                approvals: u8::from(self.proposal.is_some()),
                verifications: u8::from(self.phase == Phase::Verifying),
            },
            cancel_at: self.cancel_at,
        }
    }
}
