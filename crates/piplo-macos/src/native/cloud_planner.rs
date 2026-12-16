use super::local_planner::{REPORTS, Scored, command, snapshot, verified};
use piplo_models::{Budget, Decision};
use piplo_perception::Scope;
use piplo_planner::{Proposal, ResultState, Session as Planner};
use piplo_providers::{
    Client, Fields, Keychain, Preview, Profile, Provider, RequestError, Session,
    ledger::{Caps, Ledger, Unit},
};
use std::{
    sync::mpsc,
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type Reply = Result<(Decision, Ledger, u64, Unit), RequestError>;

enum Pending {
    Preview(Preview, Instant),
    Flight(String, mpsc::Receiver<Reply>),
    Approval(Proposal, Budget, Ledger, u64, Unit),
}

#[derive(Default)]
pub(super) struct CloudPlanner {
    profile: Profile,
    cloud: Session,
    planner: Planner,
    pending: Option<Pending>,
    worker: Option<JoinHandle<()>>,
}

impl CloudPlanner {
    pub fn set_profile(&mut self, profile: Profile, scope: Scope) {
        self.stop();
        self.profile = profile;
        self.cloud.set_context(profile, scope);
    }

    pub fn profile(&self) -> Profile {
        self.profile
    }

    pub fn awaiting_send(&self) -> bool {
        matches!(self.pending, Some(Pending::Preview(..)))
    }

    pub fn awaiting_approval(&self) -> bool {
        matches!(self.pending, Some(Pending::Approval(..)))
    }

    fn provider(&self) -> Option<Provider> {
        match self.profile {
            Profile::Offline => None,
            Profile::Hybrid => Some(Provider::Jev),
            Profile::Cloud => Some(Provider::OpenAi),
        }
    }

    pub fn indicator(&self) -> String {
        format!(
            "{:?} · destination: {}",
            self.profile,
            self.provider().map_or("none", Provider::destination)
        )
    }

    pub fn stop(&mut self) {
        self.cloud.stop();
        self.planner.stop();
        self.pending = None;
    }

    pub fn preview(&mut self, request: &str, scope: Scope) -> String {
        self.stop();
        let Some(provider) = self.provider() else {
            return "Offline; no provider request.".into();
        };
        self.cloud.set_context(self.profile, scope);
        match self.cloud.preview(
            provider,
            Fields {
                request: request.into(),
                candidates: REPORTS
                    .iter()
                    .map(|row| (row.id, row.observed_label.into()))
                    .collect(),
                image: None,
            },
            false,
        ) {
            Ok(preview) => {
                let fields = preview.fields();
                let labels = fields
                    .candidates
                    .iter()
                    .map(|(_, title)| title.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                let summary = format!(
                    "Send to {}?\nRequest: {}\nCandidates: {labels}\nText only; {} bytes; maximum local reservation: {:?}.",
                    provider.destination(),
                    fields.request,
                    preview.bytes(),
                    preview.worst_case()
                );
                self.pending = Some(Pending::Preview(
                    preview,
                    Instant::now() + Duration::from_secs(30),
                ));
                summary
            }
            Err(error) => format!("No provider request: {error:?}"),
        }
    }

    pub fn send(&mut self) -> &'static str {
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
        {
            return "Previous provider request is ending. Try again.";
        }
        if !matches!(self.pending, Some(Pending::Preview(..))) {
            return "No fresh provider preview.";
        }
        let Some(Pending::Preview(preview, deadline)) = self.pending.take() else {
            unreachable!()
        };
        if Instant::now() >= deadline {
            return "Preview expired; submit the request again.";
        }
        let Some((unit, _)) = preview.worst_case() else {
            return "Unknown provider price; not sent.";
        };
        let request = preview.fields().request.clone();
        let (answer, reply) = mpsc::sync_channel(1);
        self.worker = Some(std::thread::spawn(move || {
            let result = Ledger::open_user()
                .map_err(RequestError::from)
                .and_then(|ledger| {
                    let day = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs()
                        / 86400;
                    let client = Client::new(Keychain, ledger.clone());
                    client
                        .call(
                            preview,
                            day,
                            1,
                            Caps {
                                per_task: 50_000_000,
                                daily: 100_000_000,
                            },
                            Duration::from_secs(25),
                        )
                        .map(|decision| (decision, ledger, day, unit))
                });
            let _ = answer.try_send(result);
        }));
        self.pending = Some(Pending::Flight(request, reply));
        "Sending approved text. Stop cancels the request."
    }

    pub fn tick(&mut self, scope: Scope) -> Option<String> {
        let Pending::Flight(request, reply) = self.pending.as_ref()? else {
            return None;
        };
        let request = request.clone();
        let result = match reply.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.stop();
                return Some("Provider worker stopped; no fallback.".into());
            }
        };
        self.pending = None;
        let (decision, ledger, day, unit) = match result {
            Ok(result) => result,
            Err(error) => return Some(format!("Provider request failed: {error}; no fallback.")),
        };
        let budget = Budget {
            deadline: Instant::now() + Duration::from_secs(15),
            cancellation: Default::default(),
        };
        if let ResultState::Proposal(proposal) = self.planner.propose(
            &request,
            &snapshot(scope),
            &budget,
            Some(&mut Scored(decision)),
            None,
            verified,
        ) {
            let selected = command(proposal.step.expected)?;
            self.pending = Some(Pending::Approval(proposal, budget, ledger, day, unit));
            return Some(format!("Provider proposal: {selected} · click Approve"));
        }
        Some("Provider found no verified candidate; no fallback.".into())
    }

    pub fn approve(&mut self, scope: Scope) -> Option<(&'static str, Ledger, u64, Unit)> {
        if !matches!(self.pending, Some(Pending::Approval(..))) {
            return None;
        }
        let Some(Pending::Approval(proposal, budget, ledger, day, unit)) = self.pending.take()
        else {
            unreachable!()
        };
        let selected = command(
            self.planner
                .admit(proposal, &snapshot(scope), &budget, verified)?
                .expected,
        )?;
        Some((selected, ledger, day, unit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use piplo_perception::Window;

    #[test]
    fn native_routes_are_explicit_and_switching_revokes_preview() {
        let scope = Scope {
            window: Window {
                pid: 1,
                process_started: 1,
                id: 1,
            },
            generation: 1,
        };
        let mut planner = CloudPlanner::default();
        assert_eq!(planner.profile(), Profile::Offline);
        assert!(
            planner
                .preview("find the last report", scope)
                .contains("no provider")
        );
        planner.set_profile(Profile::Hybrid, scope);
        let preview = planner.preview("find the last report", scope);
        assert!(preview.contains(Provider::Jev.destination()));
        assert!(preview.contains("Text only"));
        planner.set_profile(Profile::Cloud, scope);
        assert_eq!(planner.send(), "No fresh provider preview.");
        assert!(
            planner
                .preview("find the last report", scope)
                .contains(Provider::OpenAi.destination())
        );
        planner.stop();
        assert_eq!(planner.send(), "No fresh provider preview.");
    }
}
