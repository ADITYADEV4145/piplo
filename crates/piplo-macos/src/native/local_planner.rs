use block2::RcBlock;
use dispatch2::{
    _dispatch_source_type_memorypressure, DispatchObject, DispatchRetained, DispatchSource,
};
use piplo_models::{
    Budget, Candidate, CandidateId, Capabilities, Crop, Decision, DecisionInput, DecisionModel,
    Expected, GroundingModel, Modality, ModelError,
    lifecycle::Lifecycle,
    quantized_metadata::{QUALIFIED_MARGIN, QuantizedMetadata, REQUIRED_PHYSICAL_MEMORY},
};
use piplo_perception::Scope;
use piplo_planner::{Binding, Proposal, ResultState, Session, Snapshot};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

pub(super) const REPORTS: [Candidate<'static>; 2] = [
    Candidate {
        id: CandidateId(1),
        observed_label: "December report",
    },
    Candidate {
        id: CandidateId(2),
        observed_label: "November report",
    },
];

struct Job {
    request: String,
    budget: Budget,
    answer: mpsc::SyncSender<Result<Decision, ModelError>>,
}

enum Pending {
    Inference(
        String,
        Scope,
        Budget,
        mpsc::Receiver<Result<Decision, ModelError>>,
    ),
    Approval(Proposal, Budget),
}

pub(super) struct LocalPlanner {
    worker: mpsc::SyncSender<Job>,
    pending: Option<Pending>,
    session: Session,
    pressure: Arc<AtomicBool>,
    pressure_reported: bool,
    source: DispatchRetained<DispatchSource>,
}

impl LocalPlanner {
    pub fn new(root: PathBuf, physical_memory: u64) -> Self {
        let (worker, jobs) = mpsc::sync_channel::<Job>(1);
        let pressure = Arc::new(AtomicBool::new(false));
        let worker_pressure = pressure.clone();
        let signal = pressure.clone();
        // SAFETY: This source takes no handle, and the handler captures only an atomic flag.
        let source = unsafe {
            let source = DispatchSource::new(
                (&raw const _dispatch_source_type_memorypressure).cast_mut(),
                0,
                0x2 | 0x4,
                None,
            );
            let handler = RcBlock::new(move || signal.store(true, Ordering::Release));
            source.set_event_handler_with_block(RcBlock::as_ptr(&handler));
            source.activate();
            source
        };
        std::thread::spawn(move || {
            let mut model = Lifecycle::new(Instant::now(), Duration::from_secs(60));
            loop {
                if worker_pressure.load(Ordering::Acquire) {
                    model.memory_pressure();
                }
                let job = match jobs.recv_timeout(Duration::from_secs(1)) {
                    Ok(job) => job,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        model.tick(Instant::now());
                        continue;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                let input = DecisionInput {
                    request: &job.request,
                    candidates: &REPORTS,
                };
                let result = model.run(
                    &job.budget,
                    || QuantizedMetadata::load_installed(&root, physical_memory, &job.budget),
                    |model| {
                        QuantizedMetadata::select(
                            &input,
                            &model.score(&input, &job.budget)?,
                            QUALIFIED_MARGIN,
                        )
                    },
                );
                let _ = job.answer.try_send(result);
            }
        });
        Self {
            worker,
            pending: None,
            session: Session::default(),
            pressure,
            pressure_reported: false,
            source,
        }
    }

    pub fn accepts(request: &str) -> bool {
        let text = request.to_ascii_lowercase();
        request.len() <= 256
            && !request.chars().any(char::is_control)
            && !text.contains(" then ")
            && ["find ", "open ", "show me "]
                .iter()
                .any(|prefix| text.starts_with(prefix))
    }

    pub fn awaiting_approval(&self) -> bool {
        matches!(self.pending, Some(Pending::Approval(..)))
    }

    pub fn stop(&mut self) {
        if let Some(Pending::Inference(_, _, budget, _) | Pending::Approval(_, budget)) =
            self.pending.take()
        {
            budget.cancellation.stop();
        }
        self.session.stop();
    }

    pub fn submit(&mut self, request: &str, scope: Scope) -> &'static str {
        self.stop();
        if self.pressure.load(Ordering::Acquire) {
            return "Deterministic mode: memory pressure; use an exact title.";
        }
        let budget = Budget {
            deadline: Instant::now() + Duration::from_secs(90),
            cancellation: Default::default(),
        };
        let (answer, reply) = mpsc::sync_channel(1);
        if self
            .worker
            .try_send(Job {
                request: request.to_owned(),
                budget: budget.clone(),
                answer,
            })
            .is_err()
        {
            return "Local model busy or unavailable; use an exact report title.";
        }
        self.pending = Some(Pending::Inference(request.to_owned(), scope, budget, reply));
        "Local Qwen3-4B (2.51 GB): loading or scoring…"
    }

    pub fn tick(&mut self, scope: Scope) -> Option<String> {
        if self.pressure.load(Ordering::Acquire) && !self.pressure_reported {
            self.pressure_reported = true;
            self.stop();
            return Some(
                "Deterministic mode: local weights unloaded due to memory pressure.".into(),
            );
        }
        let Pending::Inference(_, observed_scope, budget, answer) = self.pending.as_ref()? else {
            return None;
        };
        if *observed_scope != scope {
            self.stop();
            return None;
        }
        let result = match budget.check() {
            Err(error) => Err(error),
            Ok(()) => match answer.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(ModelError::Unavailable("local worker exited".into()))
                }
            },
        };
        let Some(Pending::Inference(request, _, budget, _)) = self.pending.take() else {
            return None;
        };
        let selection = match result {
            Ok(Decision::Clarify) => {
                return Some("Local model unsure. Use an exact report title.".into());
            }
            Ok(selection) => selection,
            Err(error) => {
                budget.cancellation.stop();
                let reason = match error {
                    ModelError::Unavailable(reason) => reason,
                    ModelError::Deadline => "deadline reached".into(),
                    _ => "request not accepted".into(),
                };
                return Some(format!("Deterministic mode: {reason}"));
            }
        };
        let budget = Budget {
            deadline: Instant::now() + Duration::from_secs(15),
            cancellation: budget.cancellation,
        };
        match self.session.propose(
            &request,
            &snapshot(scope),
            &budget,
            Some(&mut Scored(selection)),
            None,
            verified,
        ) {
            ResultState::Proposal(proposal) => {
                self.pending = Some(Pending::Approval(proposal, budget));
                let command = command(proposal.step.expected)?;
                Some(format!("Local proposal: {command} · click Approve"))
            }
            _ => Some("No verified local proposal. Use an exact title.".into()),
        }
    }

    pub fn approve(&mut self, scope: Scope) -> Option<&'static str> {
        if self.pressure.load(Ordering::Acquire)
            || !matches!(self.pending, Some(Pending::Approval(..)))
        {
            return None;
        }
        let Some(Pending::Approval(proposal, budget)) = self.pending.take() else {
            return None;
        };
        command(
            self.session
                .admit(proposal, &snapshot(scope), &budget, verified)?
                .expected,
        )
    }
}

impl Drop for LocalPlanner {
    fn drop(&mut self) {
        self.stop();
        self.source.cancel();
    }
}

pub(super) fn verified(id: CandidateId) -> bool {
    REPORTS.iter().any(|report| id == report.id)
}

pub(super) fn snapshot(scope: Scope) -> Snapshot<'static> {
    Snapshot {
        binding: Binding { scope, revision: 0 },
        observed: Instant::now(),
        candidates: &REPORTS,
    }
}

pub(super) fn command(expected: Expected) -> Option<&'static str> {
    match expected {
        Expected::Opened(CandidateId(1)) => Some("open December report"),
        Expected::Opened(CandidateId(2)) => Some("open November report"),
        Expected::Highlighted(CandidateId(1)) => Some("find December report"),
        Expected::Highlighted(CandidateId(2)) => Some("find November report"),
        _ => None,
    }
}

pub(super) struct Scored(pub Decision);

impl DecisionModel for Scored {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            modalities: &[Modality::Text],
            max_input_bytes: 1024,
            max_image_edge: 0,
            estimated_peak_bytes: REQUIRED_PHYSICAL_MEMORY,
            provenance: "qualified Qwen3-4B Q4_K_M CPU",
        }
    }
    fn decide(&mut self, _: &DecisionInput<'_>, budget: &Budget) -> Result<Decision, ModelError> {
        budget.check()?;
        Ok(self.0)
    }
}

impl GroundingModel for Scored {
    fn ground(
        &mut self,
        _: &DecisionInput<'_>,
        _: &Crop<'_>,
        _: &Budget,
    ) -> Result<Decision, ModelError> {
        Err(ModelError::InvalidInput)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use piplo_perception::Window;

    #[test]
    fn worker_reply_requires_approval_and_stop_revokes_later_replies() {
        let scope = Scope {
            window: Window {
                pid: 1,
                process_started: 1,
                id: 2,
            },
            generation: 1,
        };
        let mut local = LocalPlanner::new(PathBuf::new(), 0);
        let fake = |planner: &mut LocalPlanner| {
            let budget = Budget {
                deadline: Instant::now() + Duration::from_secs(15),
                cancellation: Default::default(),
            };
            let (sender, receiver) = mpsc::sync_channel(1);
            planner.pending = Some(Pending::Inference(
                "open the report for the final month".into(),
                scope,
                budget,
                receiver,
            ));
            sender
        };
        let answer = fake(&mut local);
        assert!(local.approve(scope).is_none());
        answer.send(Ok(Decision::Select(CandidateId(1)))).unwrap();
        assert!(local.tick(scope).unwrap().contains("click Approve"));
        assert_eq!(local.approve(scope), Some("open December report"));
        assert!(local.approve(scope).is_none());
        let late = fake(&mut local);
        local.stop();
        assert!(late.send(Ok(Decision::Select(CandidateId(1)))).is_err());
        assert!(local.tick(scope).is_none());
    }
}
