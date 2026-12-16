use crate::offline::Fixture;
use piplo_models::{
    Budget, Capabilities, Crop, Decision, DecisionInput, DecisionModel, GroundingModel, Modality,
    ModelError,
};
use piplo_planner::{Proposal, ResultState, Session as Planner};
use piplo_providers::{
    Client, Fields, Keychain, Preview, Profile, Provider, RequestError, Session,
    ledger::{Caps, Ledger, Unit},
};
use std::{
    io::{self, BufRead, Read, Write},
    sync::{Arc, mpsc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const POLL: Duration = Duration::from_millis(40);

pub fn run(output: &mut impl Write) -> io::Result<()> {
    let ledger =
        Ledger::open_user().map_err(|_| io::Error::other("cloud spend ledger unavailable"))?;
    let (send, input) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        loop {
            let mut line = String::new();
            match (&mut stdin).take(258).read_line(&mut line) {
                Ok(0) => break,
                Ok(1..=257) => {
                    if send.send(Ok(line)).is_err() {
                        break;
                    }
                }
                _ => {
                    let _ = send.send(Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "invalid or oversized command",
                    )));
                    break;
                }
            }
        }
    });
    interactive(input, output, ledger)
}

type Answer = (String, Unit, u64, Result<Decision, RequestError>);

fn interactive(
    input: mpsc::Receiver<io::Result<String>>,
    output: &mut impl Write,
    ledger: Ledger,
) -> io::Result<()> {
    let cloud = Session::default();
    let client = Arc::new(Client::new(Keychain, ledger.clone()));
    let mut fixture = Fixture::default();
    let mut planner = Planner::default();
    let mut profile = Profile::Offline;
    let mut preferred = Provider::OpenAi;
    let mut jev_enabled = false;
    let mut preview = None::<Preview>;
    let mut reply = None::<mpsc::Receiver<Answer>>;
    let mut worker = None::<std::thread::JoinHandle<()>>;
    let mut pending = None::<(Proposal, Budget, Option<(Unit, u64)>)>;
    let mut task = 0_u64;
    let caps = Caps {
        per_task: 50_000_000,
        daily: 100_000_000,
    };
    let today = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() / 86_400)
    };

    writeln!(
        output,
        "Synthetic reports only. Profile changes are explicit. Text only; no image or audio capture."
    )?;
    writeln!(
        output,
        "Commands: profile offline|hybrid|cloud; jev on|off; provider openai|jev; send; approve; stop; change; quit"
    )?;
    writeln!(output, "Offline · destination: none")?;
    loop {
        output.flush()?;
        let command = match input.recv_timeout(POLL) {
            Ok(line) => Some(line?),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => None,
        };
        if let Some(command) = command {
            let text = command.trim();
            match text {
                "" => {}
                "quit" => break,
                "send" => {
                    if worker.as_ref().is_some_and(|worker| !worker.is_finished()) {
                        writeln!(
                            output,
                            "Provider worker is still finishing; preview not sent."
                        )?;
                        continue;
                    }
                    let Some(next) = preview.take() else {
                        writeln!(output, "No outgoing fields to approve.")?;
                        continue;
                    };
                    let Some((unit, _)) = next.worst_case() else {
                        continue;
                    };
                    let (send, receive) = mpsc::sync_channel(1);
                    let client = client.clone();
                    let request = next.fields().request.clone();
                    let day = today();
                    reply = Some(receive);
                    worker = Some(std::thread::spawn(move || {
                        let result = client.call(next, day, task, caps, Duration::from_secs(20));
                        let _ = send.try_send((request, unit, day, result));
                    }));
                    writeln!(
                        output,
                        "Waiting for {} · stop remains available",
                        route(profile, preferred, jev_enabled).destination()
                    )?;
                }
                "approve" => {
                    let Some((proposal, budget, charge)) = pending.take() else {
                        writeln!(output, "No action to approve.")?;
                        continue;
                    };
                    let rows = fixture.candidates();
                    let step = planner.admit(proposal, &fixture.snapshot(&rows), &budget, |id| {
                        rows.iter().any(|row| row.id == id)
                    });
                    if let Some(step) = step
                        && fixture.dispatch_and_read_back(step.expected)
                    {
                        writeln!(output, "Verified {:?}.", step.expected)?;
                        if let Some((unit, day)) = charge {
                            ledger
                                .verified(day, unit)
                                .map_err(|_| io::Error::other("cloud spend ledger unavailable"))?;
                        }
                        spend(output, &ledger, today())?;
                    } else {
                        writeln!(output, "Stale or revoked; no effect.")?;
                    }
                }
                _ => {
                    cloud.stop();
                    planner.stop();
                    preview = None;
                    reply = None;
                    pending = None;
                    match text {
                        "stop" => writeln!(output, "Stopped; no pending work.")?,
                        "change" => {
                            fixture.change();
                            writeln!(output, "Fixture changed.")?;
                        }
                        "profile offline" => profile = Profile::Offline,
                        "profile hybrid" => profile = Profile::Hybrid,
                        "profile cloud" => profile = Profile::Cloud,
                        "jev on" => jev_enabled = true,
                        "jev off" => jev_enabled = false,
                        "provider jev" => preferred = Provider::Jev,
                        "provider openai" => preferred = Provider::OpenAi,
                        request
                            if request.starts_with("profile ")
                                || request.starts_with("provider ")
                                || request.starts_with("jev ") =>
                        {
                            writeln!(output, "Unknown setting; profile unchanged.")?;
                        }
                        request => {
                            task = task.saturating_add(1);
                            if !valid_request(request) {
                                writeln!(
                                    output,
                                    "Only a single find/open/show report request is supported."
                                )?;
                                continue;
                            }
                            let rows = fixture.candidates();
                            let snapshot = fixture.snapshot(&rows);
                            let budget = lease();
                            match planner.propose(request, &snapshot, &budget, None, None, |id| {
                                rows.iter().any(|row| row.id == id)
                            }) {
                                ResultState::Proposal(proposal) => {
                                    pending = Some((proposal, budget, None));
                                }
                                ResultState::DeterministicLimit if profile != Profile::Offline => {
                                    let provider = route(profile, preferred, jev_enabled);
                                    cloud.set_context(profile, snapshot.binding.scope);
                                    let fields = Fields {
                                        request: request.into(),
                                        candidates: rows
                                            .iter()
                                            .map(|row| (row.id, row.observed_label.to_owned()))
                                            .collect(),
                                        image: None,
                                    };
                                    match cloud.preview(provider, fields, false) {
                                        Ok(next) => {
                                            writeln!(
                                                output,
                                                "Outgoing to {} ({}): request={:?}; labels={:?}; image/audio=none; bytes={}; reservation={:?}. Type send.",
                                                provider.destination(),
                                                provider.model(),
                                                next.fields().request,
                                                next.fields().candidates,
                                                next.bytes(),
                                                next.worst_case()
                                            )?;
                                            preview = Some(next);
                                        }
                                        Err(error) => writeln!(output, "Not sent: {error:?}")?,
                                    }
                                }
                                _ => writeln!(output, "No unique exact match; no provider call.")?,
                            }
                        }
                    }
                    let destination = if profile == Profile::Offline {
                        "none"
                    } else {
                        route(profile, preferred, jev_enabled).destination()
                    };
                    writeln!(output, "{profile:?} · destination: {destination}")?;
                    if let Some((proposal, _, _)) = pending.as_ref() {
                        writeln!(
                            output,
                            "Local proposal {:?}; type approve.",
                            proposal.step.expected
                        )?;
                    }
                }
            }
        }
        if let Some(receiver) = &reply {
            match receiver.try_recv() {
                Ok((request, unit, day, result)) => {
                    reply = None;
                    match result {
                        Ok(decision) => {
                            let rows = fixture.candidates();
                            let budget = lease();
                            match planner.propose(
                                &request,
                                &fixture.snapshot(&rows),
                                &budget,
                                Some(&mut Selected(decision)),
                                None,
                                |id| rows.iter().any(|row| row.id == id),
                            ) {
                                ResultState::Proposal(proposal) => {
                                    writeln!(
                                        output,
                                        "Provider proposed {:?}; type approve.",
                                        proposal.step.expected
                                    )?;
                                    pending = Some((proposal, budget, Some((unit, day))));
                                }
                                _ => writeln!(output, "No verified candidate; no action.")?,
                            }
                        }
                        Err(error) => {
                            writeln!(output, "Provider request failed: {error:?}; no fallback.")?
                        }
                    }
                    spend(output, &ledger, today())?;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    reply = None;
                    writeln!(output, "Provider worker ended; no action.")?;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }
    Ok(())
}

fn spend(output: &mut impl Write, ledger: &Ledger, day: u64) -> io::Result<()> {
    for unit in [Unit::MicroCredit, Unit::NanoUsd] {
        let row = ledger
            .day(day, unit)
            .map_err(|_| io::Error::other("cloud spend ledger unavailable"))?;
        writeln!(
            output,
            "{unit:?}: provider={} estimated={} reserved={} cost/verified={:?}",
            row.provider,
            row.estimated,
            row.reserved,
            row.cost_per_verified_completion()
        )?;
    }
    Ok(())
}

fn route(profile: Profile, preferred: Provider, jev_enabled: bool) -> Provider {
    if profile == Profile::Hybrid && jev_enabled {
        Provider::Jev
    } else {
        preferred
    }
}

fn valid_request(request: &str) -> bool {
    let text = request.to_ascii_lowercase();
    !text.contains(" then ")
        && !text.contains('"')
        && ["find ", "open ", "show me "]
            .into_iter()
            .any(|prefix| text.starts_with(prefix))
}

fn lease() -> Budget {
    Budget {
        deadline: Instant::now() + Duration::from_secs(15),
        cancellation: Default::default(),
    }
}

pub(crate) struct Selected(pub Decision);

impl DecisionModel for Selected {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            modalities: &[Modality::Text],
            max_input_bytes: 1024,
            max_image_edge: 0,
            estimated_peak_bytes: 0,
            provenance: "scoped provider decision",
        }
    }

    fn decide(&mut self, _: &DecisionInput<'_>, budget: &Budget) -> Result<Decision, ModelError> {
        budget.check()?;
        Ok(self.0)
    }
}

impl GroundingModel for Selected {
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

    #[test]
    fn default_exact_path_needs_no_send_and_profile_change_revokes_preview() {
        let (sender, input) = mpsc::channel();
        for command in [
            "find December report",
            "approve",
            "profile hybrid",
            "jev on",
            "open last month's report",
            "profile offline",
            "send",
            "approve",
            "quit",
        ] {
            sender.send(Ok(command.into())).unwrap();
        }
        let mut output = Vec::new();
        interactive(input, &mut output, Ledger::default()).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("Offline · destination: none"));
        assert!(output.contains("Verified Highlighted(CandidateId(1))"));
        assert!(output.contains("Outgoing to https://thejevai.com/v1/systemone"));
        assert!(output.contains("image/audio=none"));
        assert!(output.contains("No outgoing fields to approve."));
        assert_eq!(output.matches("Verified ").count(), 1);
    }
}
