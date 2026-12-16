//! Serialized admission, receipt tracking and independent verification.

use piplo_actions::{
    BlockedCategory, DocumentId, Expected, Filter, FixtureCapability, MAX_AGE, Operation,
    PROPOSAL_TTL, Proposal, Purpose, Receipt, ReportControls, Request, Retry, Snapshot, Submission,
};
use piplo_perception::Scope;
use std::time::{Duration, Instant};

pub const VERIFY_TIMEOUT: Duration = Duration::from_millis(800);
pub const SESSION_TIMEOUT: Duration = Duration::from_secs(25);
const MAX_DISPATCHES: u64 = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Denial {
    Canceled,
    Busy,
    Scope,
    Stale,
    Focus,
    Permission,
    Disabled,
    Changed,
    Expired,
    Approval,
    Unsupported,
    Blocked(BlockedCategory),
    Limit,
    Rejected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Approval {
    scope: Scope,
    nonce: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Staged {
    Approve,
    AlreadyObserved(Expected),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Progress {
    Idle,
    InFlight(Receipt),
    Verified {
        receipt: Receipt,
        observed: Expected,
        stopped: bool,
    },
    RetryAvailable(Receipt),
    Uncertain(Receipt),
}

#[derive(Clone, Copy)]
struct Before {
    revision: u64,
    user_epoch: u64,
    filter: Filter,
    opened: Option<DocumentId>,
    controls: ReportControls,
}

impl From<&Snapshot> for Before {
    fn from(state: &Snapshot) -> Self {
        Self {
            revision: state.revision,
            user_epoch: state.user_epoch,
            filter: state.filter,
            opened: state.opened,
            controls: state.controls,
        }
    }
}

struct Pending {
    proposal: Proposal,
    before: Before,
    approval: Option<Approval>,
}

struct Flight {
    pending: Pending,
    receipt: Receipt,
    deadline: Instant,
    deferred_claimed: bool,
    acknowledged: bool,
}

struct Undo {
    restore: Filter,
    verified: Before,
}

/// One owner serializes all calls including cancel, takeover, admission and dispatch.
pub struct Session {
    scope: Scope,
    background_ax: bool,
    deadline: Instant,
    canceled: bool,
    serial: u64,
    nonce: u64,
    pending: Option<Pending>,
    flight: Option<Flight>,
    undo: Option<Undo>,
    filter_verified: bool,
    open_verified: bool,
    filter_attempts: u8,
    retry: Option<Before>,
}

impl Session {
    pub fn new(scope: Scope, now: Instant) -> Self {
        Self {
            scope,
            background_ax: false,
            deadline: now + SESSION_TIMEOUT,
            canceled: false,
            serial: 0,
            nonce: 0,
            pending: None,
            flight: None,
            undo: None,
            filter_verified: false,
            open_verified: false,
            filter_attempts: 0,
            retry: None,
        }
    }

    pub fn background_ax(scope: Scope, now: Instant) -> Self {
        Self {
            background_ax: true,
            ..Self::new(scope, now)
        }
    }

    pub fn confirm_deferred(
        &mut self,
        receipt: Receipt,
        actual: &Snapshot,
        now: Instant,
    ) -> Result<(), Denial> {
        if self.canceled {
            return Err(Denial::Canceled);
        }
        let flight = self
            .flight
            .as_ref()
            .filter(|flight| flight.receipt == receipt && !flight.deferred_claimed)
            .ok_or(Denial::Approval)?;
        if !self.background_ax {
            return Err(Denial::Unsupported);
        }
        if now >= flight.deadline || now >= flight.pending.proposal.expires {
            return Err(Denial::Expired);
        }
        self.check_state(actual, now)?;
        if !unchanged(flight.pending.before, actual) {
            return Err(Denial::Changed);
        }
        match flight.pending.proposal.operation {
            Operation::SetFilter(_) if actual.filter_enabled => Ok(()),
            Operation::SetFilter(_) => Err(Denial::Disabled),
            Operation::ActivateElement(id) if actual.latest_draft() == Ok(id) => Ok(()),
            Operation::ActivateElement(_) => Err(Denial::Changed),
            _ => Err(Denial::Unsupported),
        }?;
        if let Some(flight) = self.flight.as_mut() {
            flight.deferred_claimed = true;
        }
        Ok(())
    }

    /// An ACK is only transport telemetry; it cannot complete an operation or permit another one.
    pub fn acknowledge(&mut self, scope: Scope, receipt: Receipt) -> bool {
        if scope != self.scope || self.canceled {
            return false;
        }
        let Some(flight) = self
            .flight
            .as_mut()
            .filter(|flight| flight.receipt == receipt)
        else {
            return false;
        };
        !std::mem::replace(&mut flight.acknowledged, true)
    }

    pub fn cancel(&mut self) -> Progress {
        self.canceled = true;
        self.pending = None;
        self.retry = None;
        self.undo = None;
        self.flight
            .as_ref()
            .map_or(Progress::Idle, |flight| Progress::InFlight(flight.receipt))
    }

    pub fn stage(
        &mut self,
        proposal: Proposal,
        state: &Snapshot,
        now: Instant,
    ) -> Result<Staged, Denial> {
        self.stage_request(Request::Allowlisted(proposal), state, now)
    }

    pub fn stage_request(
        &mut self,
        request: Request,
        state: &Snapshot,
        now: Instant,
    ) -> Result<Staged, Denial> {
        self.pending = None;
        self.available(now)?;
        let proposal = match request {
            Request::Allowlisted(proposal) => proposal,
            Request::Blocked(category) => return Err(Denial::Blocked(category)),
            Request::Unknown => return Err(Denial::Unsupported),
        };
        self.validate(proposal, state, now)?;
        if proposal.expected.observed(state) {
            self.mark_observed(proposal.purpose);
            return Ok(Staged::AlreadyObserved(proposal.expected));
        }
        self.pending = Some(Pending {
            proposal,
            before: Before::from(state),
            approval: None,
        });
        Ok(Staged::Approve)
    }

    pub fn undo_proposal(&self, state: &Snapshot, now: Instant) -> Result<Proposal, Denial> {
        self.available(now)?;
        let undo = self.undo.as_ref().ok_or(Denial::Unsupported)?;
        let proposal = Proposal::restore(state, now, undo.restore);
        self.validate(proposal, state, now)?;
        Ok(proposal)
    }

    pub fn approve(&mut self, shown: Proposal, now: Instant) -> Result<Approval, Denial> {
        self.available(now)?;
        let pending = self.pending.as_mut().ok_or(Denial::Approval)?;
        pending.approval = None;
        if pending.proposal != shown {
            return Err(Denial::Approval);
        }
        if now >= shown.expires {
            return Err(Denial::Expired);
        }
        self.nonce = self.nonce.checked_add(1).ok_or(Denial::Limit)?;
        let approval = Approval {
            scope: self.scope,
            nonce: self.nonce,
        };
        pending.approval = Some(approval);
        Ok(approval)
    }

    pub fn dispatch(
        &mut self,
        token: Approval,
        capability: &mut impl FixtureCapability,
        now: Instant,
    ) -> Result<Receipt, Denial> {
        self.available(now)?;
        let pending = self.pending.take().ok_or(Denial::Approval)?;
        if pending.approval != Some(token) {
            return Err(Denial::Approval);
        }
        let actual = capability.read_state();
        // The capability and this owner run synchronously; neither pumps input while admitting.
        let now = now.max(actual.sampled);
        self.available(now)?;
        self.validate(pending.proposal, &actual, now)?;
        if !unchanged(pending.before, &actual) {
            return Err(Denial::Changed);
        }
        self.serial += 1;
        let receipt = Receipt {
            serial: self.serial,
            purpose: pending.proposal.purpose,
        };
        if receipt.purpose == Purpose::FilterReports {
            self.filter_attempts += 1;
            self.retry = None;
        }
        match capability.submit(pending.proposal.operation, receipt) {
            Submission::Submitted => {
                self.flight = Some(Flight {
                    pending,
                    receipt,
                    deadline: (now + VERIFY_TIMEOUT).min(self.deadline),
                    deferred_claimed: false,
                    acknowledged: false,
                });
                Ok(receipt)
            }
            Submission::Rejected => {
                self.cancel();
                Err(Denial::Rejected)
            }
        }
    }

    pub fn poll(&mut self, capability: &impl FixtureCapability, now: Instant) -> Progress {
        let Some(flight) = self.flight.take() else {
            return Progress::Idle;
        };
        let state = capability.read_state();
        let now = now.max(state.sampled);
        let before = flight.pending.before;
        let proposal = flight.pending.proposal;
        if self.check_state(&state, now).is_err()
            || state.user_epoch != before.user_epoch
            || state.revision < before.revision
        {
            self.cancel();
            return Progress::Uncertain(flight.receipt);
        }
        let postcondition = proposal.expected.observed(&state)
            && match proposal.expected {
                Expected::Filter(_) => {
                    state.opened == before.opened && state.controls == before.controls
                }
                Expected::Document(id) => {
                    state.filter == Filter::December
                        && state.latest_draft() == Ok(id)
                        && state.controls == before.controls
                }
                Expected::Note(note) => {
                    state.filter == before.filter
                        && state.opened == before.opened
                        && state.controls
                            == (ReportControls {
                                note: Some(note),
                                ..before.controls
                            })
                }
                Expected::Page(page) => {
                    state.filter == before.filter
                        && state.opened == before.opened
                        && state.controls
                            == (ReportControls {
                                page: Some(page),
                                ..before.controls
                            })
                }
                Expected::Selected(id) => {
                    state.filter == before.filter
                        && state.opened == before.opened
                        && state.controls
                            == (ReportControls {
                                selected: Some(id),
                                ..before.controls
                            })
                }
                Expected::Focused | Expected::StateRead => false,
            };
        if state.revision > before.revision
            && postcondition
            && (!self.background_ax || flight.deferred_claimed)
        {
            if !self.canceled {
                self.mark_observed(proposal.purpose);
                match proposal.purpose {
                    Purpose::FilterReports => {
                        self.undo = Some(Undo {
                            restore: before.filter,
                            verified: Before::from(&state),
                        })
                    }
                    Purpose::OpenLatestDraft => {
                        if let Some(undo) = self.undo.as_mut()
                            && undo.verified.revision == before.revision
                        {
                            undo.verified = Before::from(&state);
                        }
                    }
                    Purpose::RestoreFilter => self.undo = None,
                    Purpose::InspectFixture | Purpose::EditFixtureNote | Purpose::BrowseReports => {
                    }
                }
            }
            return Progress::Verified {
                receipt: flight.receipt,
                observed: proposal.expected,
                stopped: self.canceled,
            };
        }
        if now < flight.deadline {
            let receipt = flight.receipt;
            self.flight = Some(flight);
            return Progress::InFlight(receipt);
        }
        if !self.canceled
            && now < self.deadline
            && proposal.retry == Retry::OnceIfUnchanged
            && self.filter_attempts == 1
            && unchanged(before, &state)
        {
            self.retry = Some(before);
            return Progress::RetryAvailable(flight.receipt);
        }
        self.cancel();
        Progress::Uncertain(flight.receipt)
    }

    fn available(&self, now: Instant) -> Result<(), Denial> {
        if self.canceled {
            return Err(Denial::Canceled);
        }
        if self.flight.is_some() {
            return Err(Denial::Busy);
        }
        if self.serial >= MAX_DISPATCHES {
            return Err(Denial::Limit);
        }
        if now >= self.deadline {
            return Err(Denial::Expired);
        }
        Ok(())
    }

    fn check_state(&self, state: &Snapshot, now: Instant) -> Result<(), Denial> {
        if self.scope != state.scope {
            return Err(Denial::Scope);
        }
        if !state.authorized {
            return Err(Denial::Permission);
        }
        if !self.background_ax && !state.focused {
            return Err(Denial::Focus);
        }
        if now
            .checked_duration_since(state.sampled)
            .is_none_or(|age| age > MAX_AGE)
        {
            return Err(Denial::Stale);
        }
        Ok(())
    }

    fn validate(&self, proposal: Proposal, state: &Snapshot, now: Instant) -> Result<(), Denial> {
        self.check_state(state, now)?;
        if proposal.scope != self.scope {
            return Err(Denial::Scope);
        }
        if proposal.revision != state.revision {
            return Err(Denial::Stale);
        }
        if now >= proposal.expires || proposal.expires > now + PROPOSAL_TTL {
            return Err(Denial::Expired);
        }
        if self.background_ax
            && !matches!(
                proposal.operation,
                Operation::SetFilter(_) | Operation::ActivateElement(_) | Operation::ReadState
            )
        {
            return Err(Denial::Unsupported);
        }
        match (
            proposal.purpose,
            proposal.operation,
            proposal.expected,
            proposal.retry,
        ) {
            (
                Purpose::FilterReports,
                Operation::SetFilter(Filter::December),
                Expected::Filter(Filter::December),
                Retry::OnceIfUnchanged,
            ) if !self.filter_verified
                && (self.filter_attempts == 0
                    || self.retry.is_some_and(|before| unchanged(before, state))) =>
            {
                if !state.filter_enabled {
                    return Err(Denial::Disabled);
                }
            }
            (
                Purpose::OpenLatestDraft,
                Operation::ActivateElement(doc),
                Expected::Document(wanted),
                Retry::Never,
            ) if doc == wanted
                && self.filter_verified
                && !self.open_verified
                && state.filter == Filter::December =>
            {
                if state.latest_draft() != Ok(doc) {
                    return Err(Denial::Changed);
                }
            }
            (
                Purpose::RestoreFilter,
                Operation::SetFilter(filter),
                Expected::Filter(wanted),
                Retry::Never,
            ) if filter == wanted
                && self.undo.as_ref().is_some_and(|undo| {
                    undo.restore == filter && unchanged(undo.verified, state)
                }) =>
            {
                if !state.filter_enabled {
                    return Err(Denial::Disabled);
                }
            }
            (Purpose::InspectFixture, Operation::FocusWindow, Expected::Focused, Retry::Never)
            | (Purpose::InspectFixture, Operation::ReadState, Expected::StateRead, Retry::Never) => {
            }
            (
                Purpose::EditFixtureNote,
                Operation::InsertText(note),
                Expected::Note(wanted),
                Retry::Never,
            ) if note == wanted => {}
            (
                Purpose::BrowseReports,
                Operation::Scroll(page),
                Expected::Page(wanted),
                Retry::Never,
            ) if page == wanted => {}
            (
                Purpose::BrowseReports,
                Operation::SelectRow(id),
                Expected::Selected(wanted),
                Retry::Never,
            ) if id == wanted => {
                if state.rows.len() > piplo_actions::MAX_ROWS {
                    return Err(Denial::Changed);
                }
                let mut matches = state.rows.iter().filter(|row| row.document == id);
                let row = matches.next().ok_or(Denial::Changed)?;
                if matches.next().is_some() {
                    return Err(Denial::Changed);
                }
                if !row.enabled {
                    return Err(Denial::Disabled);
                }
            }
            _ => return Err(Denial::Unsupported),
        }
        Ok(())
    }

    fn mark_observed(&mut self, purpose: Purpose) {
        match purpose {
            Purpose::FilterReports => self.filter_verified = true,
            Purpose::OpenLatestDraft => self.open_verified = true,
            Purpose::RestoreFilter => self.undo = None,
            Purpose::InspectFixture | Purpose::EditFixtureNote | Purpose::BrowseReports => {}
        }
    }
}

fn unchanged(before: Before, state: &Snapshot) -> bool {
    before.revision == state.revision
        && before.user_epoch == state.user_epoch
        && before.filter == state.filter
        && before.opened == state.opened
        && before.controls == state.controls
}
