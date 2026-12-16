use piplo_models::{Budget, Cancellation, Candidate, CandidateId, Expected};
use piplo_perception::{Scope, Window};
use piplo_planner::{Binding, ResultState, Session, Snapshot};
use std::{
    io::{self, BufRead, Read, Write},
    time::{Duration, Instant},
};

pub fn run(mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    writeln!(
        output,
        "Piplo · Deterministic no-model mode (synthetic reports)"
    )?;
    writeln!(
        output,
        "Use an exact report title with find or open. Paraphrases and visual requests are unavailable."
    )?;
    writeln!(
        output,
        "Controls: approve, change, stop, quit. Join two exact commands with 'then'."
    )?;
    let mut session = Session::default();
    let mut pending = None;
    let mut continuation: Option<String> = None;
    let mut state = Fixture::default();
    let mut line = String::new();
    loop {
        line.clear();
        output.flush()?;
        let bytes = (&mut input).take(258).read_line(&mut line)?;
        if bytes > 257 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "offline command exceeds 256 bytes",
            ));
        }
        match line.trim() {
            "" if bytes == 0 => return Ok(()),
            "" => continue,
            "quit" => return Ok(()),
            "stop" => {
                continuation = None;
                if let Some((_, budget)) = pending.take() {
                    let budget: Budget = budget;
                    budget.cancellation.stop();
                }
                session.stop();
                writeln!(output, "Stopped.")?;
            }
            "change" => {
                state.change();
                writeln!(output, "Fixture changed.")?;
            }
            "approve" => {
                let Some((proposal, budget)) = pending.take() else {
                    writeln!(output, "Nothing to approve.")?;
                    continue;
                };
                let candidates = state.candidates();
                let Some(step) =
                    session.admit(proposal, &state.snapshot(&candidates), &budget, |id| {
                        candidates.iter().any(|row| row.id == id)
                    })
                else {
                    continuation = None;
                    writeln!(output, "Stale or revoked. No effect.")?;
                    continue;
                };
                if state.dispatch_and_read_back(step.expected) {
                    writeln!(output, "Verified {:?}.", step.expected)?;
                    if let Some(next) = continuation.take() {
                        pending = propose(&mut session, &state, &next, &mut output)?;
                    }
                } else {
                    continuation = None;
                }
            }
            request => {
                let (first, next) = request.split_once(" then ").unwrap_or((request, ""));
                if next.contains(" then ") || (first != request && next.is_empty()) {
                    pending = None;
                    continuation = None;
                    session.stop();
                    writeln!(output, "Use at most two report commands.")?;
                    continue;
                }
                pending = propose(&mut session, &state, first, &mut output)?;
                continuation = (pending.is_some() && !next.is_empty()).then(|| next.to_owned());
            }
        }
    }
}

fn propose(
    session: &mut Session,
    state: &Fixture,
    request: &str,
    output: &mut impl Write,
) -> io::Result<Option<(piplo_planner::Proposal, Budget)>> {
    let budget = Budget {
        deadline: Instant::now() + Duration::from_secs(15),
        cancellation: Cancellation::default(),
    };
    let candidates = state.candidates();
    match session.propose(
        request,
        &state.snapshot(&candidates),
        &budget,
        None,
        None,
        |id| candidates.iter().any(|row| row.id == id),
    ) {
        ResultState::Proposal(proposal) => {
            writeln!(
                output,
                "Proposed {:?}; type approve.",
                proposal.step.expected
            )?;
            return Ok(Some((proposal, budget)));
        }
        ResultState::DeterministicLimit | ResultState::Clarify => {
            writeln!(output, "No unique exact match. Use a listed report title.")?;
        }
        _ => writeln!(output, "Cannot plan this request.")?,
    }
    Ok(None)
}

#[derive(Default)]
pub(crate) struct Fixture {
    revision: u64,
    changed: bool,
    opened: Option<CandidateId>,
    highlighted: Option<CandidateId>,
}

impl Fixture {
    pub(crate) fn change(&mut self) {
        self.revision += 1;
        self.changed = true;
    }

    pub(crate) fn dispatch_and_read_back(&mut self, expected: Expected) -> bool {
        match expected {
            Expected::Highlighted(id) => self.highlighted = Some(id),
            Expected::Opened(id) => self.opened = Some(id),
        }
        match expected {
            Expected::Highlighted(id) => self.highlighted == Some(id),
            Expected::Opened(id) => self.opened == Some(id),
        }
    }

    pub(crate) fn candidates(&self) -> [Candidate<'static>; 2] {
        [
            Candidate {
                id: CandidateId(1),
                observed_label: if self.changed {
                    "December archive"
                } else {
                    "December report"
                },
            },
            Candidate {
                id: CandidateId(2),
                observed_label: "November report",
            },
        ]
    }

    pub(crate) fn snapshot<'a>(&self, candidates: &'a [Candidate<'a>]) -> Snapshot<'a> {
        Snapshot {
            binding: Binding {
                scope: Scope {
                    window: Window {
                        pid: 1,
                        process_started: 1,
                        id: 1,
                    },
                    generation: 0,
                },
                revision: self.revision,
            },
            observed: Instant::now(),
            candidates,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_require_separate_approval_and_reject_changed_fixture() {
        let mut output = Vec::new();
        run(&b"find December report then open November report\napprove\nchange\napprove\nfind December archive then open November report\napprove\napprove\nquit\n"[..], &mut output).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains(
            "Verified Highlighted(CandidateId(1)).\nProposed Opened(CandidateId(2)); type approve."
        ));
        assert!(output.contains("Fixture changed.\nStale or revoked. No effect."));
        assert_eq!(
            output.matches("Verified Opened(CandidateId(2)).").count(),
            1
        );
    }

    #[test]
    fn no_model_discloses_limits_and_rejects_changed_state_and_stop() {
        let mut output = Vec::new();
        run(&b"find the report for year-end\nopen the December report\nchange\napprove\nfind November report\nstop\napprove\nopen December archive\napprove\nquit\n"[..], &mut output).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("Deterministic no-model mode"));
        assert!(output.contains("No unique exact match."));
        assert!(output.contains("Stale or revoked. No effect."));
        assert!(output.contains("Stopped.\nNothing to approve."));
        assert_eq!(output.matches("Verified").count(), 1);
        assert!(output.contains("Verified Opened(CandidateId(1))."));
    }
}
