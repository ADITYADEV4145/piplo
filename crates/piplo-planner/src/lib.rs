use piplo_models::{
    Budget, Candidate, CandidateId, Crop, Decision, DecisionInput, Expected, GroundingModel,
    Modality, ModelError, Step,
};
use piplo_perception::Scope;
use std::time::{Duration, Instant};

const MAX_CANDIDATES: usize = 8;
const MAX_REQUEST: usize = 256;
const MAX_LABEL: usize = 80;
const LEASE: Duration = Duration::from_secs(15);
const FRESH: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub scope: Scope,
    pub revision: u64,
}

pub struct Snapshot<'a> {
    pub binding: Binding,
    pub observed: Instant,
    pub candidates: &'a [Candidate<'a>],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Known,
    Metadata,
    Visual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Proposal {
    pub step: Step,
    pub route: Route,
    binding: Binding,
    generation: u64,
    expires: Instant,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ResultState {
    Proposal(Proposal),
    Clarify,
    DeterministicLimit,
    Stale,
    Invalid,
    Model(ModelError),
}

#[derive(Default)]
pub struct Session {
    generation: u64,
    proposal: Option<Proposal>,
}

impl Session {
    pub fn stop(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.proposal = None;
    }

    pub fn propose(
        &mut self,
        request: &str,
        snapshot: &Snapshot<'_>,
        budget: &Budget,
        model: Option<&mut dyn GroundingModel>,
        crop: Option<&Crop<'_>>,
        verify: impl Fn(CandidateId) -> bool,
    ) -> ResultState {
        self.stop();
        if !valid_snapshot(snapshot) || !valid_text(request, MAX_REQUEST) {
            return ResultState::Invalid;
        }
        if !fresh(snapshot, Instant::now()) {
            return ResultState::Stale;
        }
        if let Err(error) = budget.check() {
            return ResultState::Model(error);
        }
        let normalized = request.to_ascii_lowercase();
        let (open, query) = if let Some(query) = normalized.strip_prefix("open ") {
            (true, query)
        } else {
            (
                false,
                normalized
                    .strip_prefix("find ")
                    .or_else(|| normalized.strip_prefix("show me "))
                    .unwrap_or(&normalized),
            )
        };
        let query = query.strip_prefix("the ").unwrap_or(query);
        let mut exact = snapshot
            .candidates
            .iter()
            .filter(|candidate| candidate.observed_label.eq_ignore_ascii_case(query));
        let (id, route) = if let Some(candidate) = exact.next() {
            if exact.next().is_some() || !verify(candidate.id) {
                return ResultState::Clarify;
            }
            (candidate.id, Route::Known)
        } else {
            let Some(model) = model else {
                return ResultState::DeterministicLimit;
            };
            let caps = model.capabilities();
            let text_bytes = request.len()
                + snapshot
                    .candidates
                    .iter()
                    .map(|c| c.observed_label.len())
                    .sum::<usize>();
            if !caps.modalities.contains(&Modality::Text) || text_bytes > caps.max_input_bytes {
                return ResultState::Invalid;
            }
            let input = DecisionInput {
                request,
                candidates: snapshot.candidates,
            };
            let decision = model.decide(&input, budget);
            match admit_decision(decision, snapshot, &verify) {
                Ok(Some(id)) => (id, Route::Metadata),
                Ok(None) => {
                    let Some(crop) = crop.filter(|_| caps.modalities.contains(&Modality::Rgb))
                    else {
                        return ResultState::Clarify;
                    };
                    if crop.validate(caps.max_image_edge).is_err() {
                        return ResultState::Invalid;
                    }
                    if let Err(error) = budget.check() {
                        return ResultState::Model(error);
                    }
                    match admit_decision(model.ground(&input, crop, budget), snapshot, &verify) {
                        Ok(Some(id)) => (id, Route::Visual),
                        Ok(None) => return ResultState::Clarify,
                        Err(state) => return state,
                    }
                }
                Err(state) => return state,
            }
        };
        if let Err(error) = budget.check() {
            return ResultState::Model(error);
        }
        let now = Instant::now();
        let expected = if open {
            Expected::Opened(id)
        } else {
            Expected::Highlighted(id)
        };
        let proposal = Proposal {
            step: Step {
                candidate: id,
                expected,
            },
            route,
            binding: snapshot.binding,
            generation: self.generation,
            expires: budget.deadline.min(now + LEASE),
        };
        self.proposal = Some(proposal);
        ResultState::Proposal(proposal)
    }

    pub fn admit(
        &mut self,
        approved: Proposal,
        actual: &Snapshot<'_>,
        budget: &Budget,
        verify: impl Fn(CandidateId) -> bool,
    ) -> Option<Step> {
        let ready = self.proposal.take()?;
        let now = Instant::now();
        (ready == approved
            && ready.generation == self.generation
            && ready.binding == actual.binding
            && now < ready.expires
            && budget.check().is_ok()
            && valid_snapshot(actual)
            && fresh(actual, now)
            && actual
                .candidates
                .iter()
                .any(|c| c.id == ready.step.candidate)
            && verify(ready.step.candidate))
        .then_some(ready.step)
    }
}

fn valid_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max && !text.chars().any(char::is_control)
}

fn valid_snapshot(snapshot: &Snapshot<'_>) -> bool {
    let candidates = snapshot.candidates;
    !candidates.is_empty()
        && candidates.len() <= MAX_CANDIDATES
        && candidates.iter().enumerate().all(|(i, c)| {
            c.id.0 != 0
                && valid_text(c.observed_label, MAX_LABEL)
                && candidates[..i].iter().all(|prior| prior.id != c.id)
        })
}

fn fresh(snapshot: &Snapshot<'_>, now: Instant) -> bool {
    now.checked_duration_since(snapshot.observed)
        .is_some_and(|age| age <= FRESH)
}

fn admit_decision(
    decision: Result<Decision, ModelError>,
    snapshot: &Snapshot<'_>,
    verify: &impl Fn(CandidateId) -> bool,
) -> Result<Option<CandidateId>, ResultState> {
    match decision {
        Ok(Decision::Select(id)) if !snapshot.candidates.iter().any(|c| c.id == id) => {
            Err(ResultState::Invalid)
        }
        Ok(Decision::Select(id)) if verify(id) => Ok(Some(id)),
        Ok(_) => Ok(None),
        Err(error) => Err(ResultState::Model(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use piplo_models::{Cancellation, Capabilities, DecisionModel};
    use piplo_perception::Window;

    struct Fake {
        decision: Decision,
        grounded: Decision,
        calls: u8,
    }
    impl DecisionModel for Fake {
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                modalities: &[Modality::Text, Modality::Rgb],
                max_input_bytes: 2_048,
                max_image_edge: 512,
                estimated_peak_bytes: 1,
                provenance: "synthetic",
            }
        }
        fn decide(&mut self, _: &DecisionInput<'_>, _: &Budget) -> Result<Decision, ModelError> {
            self.calls += 1;
            Ok(self.decision)
        }
    }
    impl GroundingModel for Fake {
        fn ground(
            &mut self,
            _: &DecisionInput<'_>,
            _: &Crop<'_>,
            _: &Budget,
        ) -> Result<Decision, ModelError> {
            self.calls += 1;
            Ok(self.grounded)
        }
    }
    fn snapshot<'a>(candidates: &'a [Candidate<'a>]) -> Snapshot<'a> {
        Snapshot {
            binding: Binding {
                scope: Scope {
                    window: Window {
                        pid: 1,
                        process_started: 2,
                        id: 3,
                    },
                    generation: 4,
                },
                revision: 1,
            },
            observed: Instant::now(),
            candidates,
        }
    }
    fn budget() -> Budget {
        Budget {
            deadline: Instant::now() + Duration::from_secs(30),
            cancellation: Cancellation::default(),
        }
    }
    const CANDIDATES: [Candidate<'static>; 2] = [
        Candidate {
            id: CandidateId(1),
            observed_label: "December report",
        },
        Candidate {
            id: CandidateId(2),
            observed_label: "November report",
        },
    ];

    #[test]
    fn known_commands_skip_model_and_require_the_same_fresh_approval() {
        let mut session = Session::default();
        let mut fake = Fake {
            decision: Decision::Clarify,
            grounded: Decision::Clarify,
            calls: 0,
        };
        let mut snapshot = snapshot(&CANDIDATES);
        let budget = budget();
        let ResultState::Proposal(proposal) = session.propose(
            "Open the December report",
            &snapshot,
            &budget,
            Some(&mut fake),
            None,
            |_| true,
        ) else {
            panic!()
        };
        assert_eq!(fake.calls, 0);
        assert_eq!(proposal.step.expected, Expected::Opened(CandidateId(1)));
        snapshot.binding.revision += 1;
        assert!(
            session
                .admit(proposal, &snapshot, &budget, |_| true)
                .is_none()
        );
        snapshot.binding.revision -= 1;
        assert!(
            session
                .admit(proposal, &snapshot, &budget, |_| true)
                .is_none()
        );
    }

    #[test]
    fn visual_escalates_only_once_and_stop_revokes_the_result() {
        let mut session = Session::default();
        let mut fake = Fake {
            decision: Decision::Clarify,
            grounded: Decision::Select(CandidateId(2)),
            calls: 0,
        };
        let snapshot = snapshot(&CANDIDATES);
        let budget = budget();
        let crop = Crop {
            width: 1,
            height: 1,
            rgb: &[0; 3],
        };
        let ResultState::Proposal(proposal) = session.propose(
            "show the blue report",
            &snapshot,
            &budget,
            Some(&mut fake),
            Some(&crop),
            |id| id == CandidateId(2),
        ) else {
            panic!()
        };
        assert_eq!(fake.calls, 2);
        assert_eq!(proposal.route, Route::Visual);
        session.stop();
        assert!(
            session
                .admit(proposal, &snapshot, &budget, |_| true)
                .is_none()
        );
    }

    #[test]
    fn model_cannot_invent_ids_and_ambiguous_metadata_never_picks_a_row() {
        let mut session = Session::default();
        let mut fake = Fake {
            decision: Decision::Select(CandidateId(999)),
            grounded: Decision::Clarify,
            calls: 0,
        };
        let explicit = snapshot(&CANDIDATES);
        let budget = budget();
        assert_eq!(
            session.propose(
                "select one",
                &explicit,
                &budget,
                Some(&mut fake),
                None,
                |_| true
            ),
            ResultState::Invalid
        );
        let labels = CANDIDATES.map(|c| Candidate {
            observed_label: "Report",
            ..c
        });
        assert_eq!(
            session.propose(
                "open report",
                &snapshot(&labels),
                &budget,
                None,
                None,
                |_| true
            ),
            ResultState::Clarify
        );
    }
}
