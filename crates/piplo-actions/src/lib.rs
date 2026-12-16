//! Typed actions for the isolated report fixture. No input injection capability.

use piplo_perception::Scope;
use std::time::{Duration, Instant};

pub const MAX_ROWS: usize = 64;
pub const MAX_AGE: Duration = Duration::from_millis(250);
pub const PROPOSAL_TTL: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DocumentId(pub u32);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Filter {
    All,
    December,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FixtureNote {
    ReviewDecember,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReportPage {
    First,
    Last,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ReportControls {
    pub note: Option<FixtureNote>,
    pub page: Option<ReportPage>,
    pub selected: Option<DocumentId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Row {
    pub document: DocumentId,
    pub december: bool,
    pub draft_rank: Option<u32>,
    pub enabled: bool,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub scope: Scope,
    pub revision: u64,
    pub sampled: Instant,
    pub focused: bool,
    pub authorized: bool,
    pub filter_enabled: bool,
    pub user_epoch: u64,
    pub filter: Filter,
    pub opened: Option<DocumentId>,
    pub controls: ReportControls,
    pub rows: Vec<Row>,
}

impl Snapshot {
    pub fn latest_draft(&self) -> Result<DocumentId, SelectionError> {
        if self.rows.len() > MAX_ROWS {
            return Err(SelectionError::Ambiguous);
        }
        let mut best = None;
        let mut tied = false;
        for (index, row) in self.rows.iter().enumerate() {
            if self.rows[..index]
                .iter()
                .any(|other| other.document == row.document)
            {
                return Err(SelectionError::Ambiguous);
            }
            let Some(rank) = row.draft_rank.filter(|_| row.december) else {
                continue;
            };
            match best {
                Some((highest, _)) if rank < highest => {}
                Some((highest, _)) if rank == highest => tied = true,
                _ => {
                    best = Some((rank, row));
                    tied = false;
                }
            }
        }
        match best {
            _ if tied => Err(SelectionError::Ambiguous),
            Some((_, row)) if row.enabled => Ok(row.document),
            Some(_) => Err(SelectionError::Disabled),
            None => Err(SelectionError::Missing),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectionError {
    Ambiguous,
    Missing,
    Disabled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    FocusWindow,
    ActivateElement(DocumentId),
    SetFilter(Filter),
    InsertText(FixtureNote),
    Scroll(ReportPage),
    SelectRow(DocumentId),
    ReadState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    Window,
    Filter,
    Note,
    ReportList,
    Row(DocumentId),
}

impl Operation {
    pub const fn target(self) -> Target {
        match self {
            Self::FocusWindow | Self::ReadState => Target::Window,
            Self::ActivateElement(id) | Self::SelectRow(id) => Target::Row(id),
            Self::SetFilter(_) => Target::Filter,
            Self::InsertText(_) => Target::Note,
            Self::Scroll(_) => Target::ReportList,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Purpose {
    FilterReports,
    OpenLatestDraft,
    RestoreFilter,
    InspectFixture,
    EditFixtureNote,
    BrowseReports,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockedCategory {
    Send,
    Payment,
    Destructive,
    Permissions,
    Credentials,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    Allowlisted(Proposal),
    Blocked(BlockedCategory),
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Retry {
    Never,
    OnceIfUnchanged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Expected {
    Filter(Filter),
    Document(DocumentId),
    Focused,
    Note(FixtureNote),
    Page(ReportPage),
    Selected(DocumentId),
    StateRead,
}

impl Expected {
    pub fn observed(self, state: &Snapshot) -> bool {
        match self {
            Self::Filter(filter) => state.filter == filter,
            Self::Document(document) => state.opened == Some(document),
            Self::Focused => state.focused,
            Self::Note(note) => state.controls.note == Some(note),
            Self::Page(page) => state.controls.page == Some(page),
            Self::Selected(document) => state.controls.selected == Some(document),
            Self::StateRead => true,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Proposal {
    pub scope: Scope,
    pub revision: u64,
    pub purpose: Purpose,
    pub operation: Operation,
    pub expires: Instant,
    pub expected: Expected,
    pub retry: Retry,
}

impl Proposal {
    pub fn december(snapshot: &Snapshot, now: Instant) -> Self {
        Self::new(
            snapshot,
            now,
            Purpose::FilterReports,
            Operation::SetFilter(Filter::December),
            Expected::Filter(Filter::December),
            Retry::OnceIfUnchanged,
        )
    }

    pub fn latest(snapshot: &Snapshot, now: Instant) -> Result<Self, SelectionError> {
        let document = snapshot.latest_draft()?;
        Ok(Self::new(
            snapshot,
            now,
            Purpose::OpenLatestDraft,
            Operation::ActivateElement(document),
            Expected::Document(document),
            Retry::Never,
        ))
    }

    pub fn restore(snapshot: &Snapshot, now: Instant, filter: Filter) -> Self {
        Self::new(
            snapshot,
            now,
            Purpose::RestoreFilter,
            Operation::SetFilter(filter),
            Expected::Filter(filter),
            Retry::Never,
        )
    }

    pub fn new(
        snapshot: &Snapshot,
        now: Instant,
        purpose: Purpose,
        operation: Operation,
        expected: Expected,
        retry: Retry,
    ) -> Self {
        Self {
            scope: snapshot.scope,
            revision: snapshot.revision,
            purpose,
            operation,
            expires: now + PROPOSAL_TTL,
            expected,
            retry,
        }
    }
}

/// Receipt identifiers and operation kinds contain no window text or payload.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Receipt {
    pub serial: u64,
    pub purpose: Purpose,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Submission {
    /// The call crossed the dispatch boundary; readback must establish completion.
    Submitted,
    /// The capability guarantees no mutation occurred.
    Rejected,
}

pub trait FixtureCapability {
    fn read_state(&self) -> Snapshot;
    fn submit(&mut self, operation: Operation, receipt: Receipt) -> Submission;
}

pub fn is_fixture_request(text: &str) -> bool {
    text.trim()
        .trim_end_matches(['.', '?'])
        .eq_ignore_ascii_case("Filter reports to December and open the latest draft")
}
