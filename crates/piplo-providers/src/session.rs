use crate::{
    Credentials, Error, Fields, Provider, Transport,
    ledger::{BudgetError, Caps, Ledger, Rate, Unit, Usage},
    protocol::{MAX_OUTPUT, Reply},
    transport::check,
};
use piplo_models::{Budget, Cancellation, Decision};
use piplo_perception::Scope;
use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::sync::watch;

const JEV: Rate = Rate {
    dated: "2026-12-16",
    unit: Unit::MicroCredit,
    input: 630,
    cached_input: 630,
    output: 0,
    image: None,
    audio_millis: None,
    minimum: 1_000_000,
};
const OPENAI: Rate = Rate {
    dated: "2026-12-16",
    unit: Unit::NanoUsd,
    input: 2_500,
    cached_input: 250,
    output: 15_000,
    image: Some(0),
    audio_millis: None,
    minimum: 0,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Profile {
    #[default]
    Offline,
    Hybrid,
    Cloud,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestError {
    Offline,
    ImageConsent,
    Stale,
    Busy,
    Provider(Error),
    Budget(BudgetError),
}

impl From<Error> for RequestError {
    fn from(error: Error) -> Self {
        Self::Provider(error)
    }
}

impl std::fmt::Display for RequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::Provider(Error::HttpStatus {
                provider,
                status: 401,
            }) => {
                write!(f, "{} rejected the API key (401)", provider.name())
            }
            Self::Provider(Error::HttpStatus {
                provider,
                status: 429,
            }) => {
                write!(f, "{} rate limited the request (429)", provider.name())
            }
            Self::Provider(Error::HttpStatus { provider, status }) => {
                write!(f, "{} returned HTTP {status}", provider.name())
            }
            _ => write!(f, "{self:?}"),
        }
    }
}

impl From<BudgetError> for RequestError {
    fn from(error: BudgetError) -> Self {
        Self::Budget(error)
    }
}

struct Generation {
    cancel: Cancellation,
    abort: watch::Sender<bool>,
    in_flight: bool,
}

#[derive(Default)]
struct State {
    profile: Profile,
    scope: Option<Scope>,
    generation: Option<Arc<Mutex<Generation>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

#[derive(Default)]
pub struct Session {
    state: Mutex<State>,
}

pub struct Preview {
    provider: Provider,
    fields: Fields,
    wire: Vec<u8>,
    generation: Arc<Mutex<Generation>>,
}

impl Preview {
    pub fn provider(&self) -> Provider {
        self.provider
    }
    pub fn fields(&self) -> &Fields {
        &self.fields
    }
    pub fn bytes(&self) -> usize {
        self.wire.len()
    }
    pub fn worst_case(&self) -> Option<(Unit, u64)> {
        let (rate, ceiling) = self.pricing();
        rate.worst_case(ceiling).map(|amount| (rate.unit, amount))
    }

    fn pricing(&self) -> (Rate, Usage) {
        let rate = match self.provider {
            Provider::Jev => JEV,
            Provider::OpenAi => OPENAI,
            Provider::LunaFixture => Rate {
                dated: "2026-11-18",
                unit: Unit::NanoUsd,
                input: 100,
                cached_input: 10,
                output: 500,
                image: None,
                audio_millis: None,
                minimum: 0,
            },
        };
        let images = u64::from(self.fields.image.is_some());
        let input = self.wire.len() as u64 + 4096 + images * 4096;
        // Jev charges at least one whole credit; round the reservation up to the next credit.
        let rate = if self.provider == Provider::Jev {
            Rate {
                minimum: (input * JEV.input).div_ceil(1_000_000) * 1_000_000,
                ..rate
            }
        } else {
            rate
        };
        (
            rate,
            Usage {
                input,
                images,
                output: MAX_OUTPUT,
                ..Usage::default()
            },
        )
    }
}

impl Session {
    pub fn set_context(&self, profile: Profile, scope: Scope) {
        let mut state = lock(&self.state);
        if state.profile != profile || state.scope != Some(scope) {
            Self::invalidate(&mut state);
            state.profile = profile;
            state.scope = Some(scope);
        }
    }

    fn invalidate(state: &mut State) {
        if let Some(generation) = state.generation.take() {
            let generation = lock(&generation);
            generation.cancel.stop();
            generation.abort.send_replace(true);
        }
    }

    pub fn stop(&self) {
        Self::invalidate(&mut lock(&self.state));
    }

    pub fn preview(
        &self,
        provider: Provider,
        fields: Fields,
        allow_image: bool,
    ) -> Result<Preview, RequestError> {
        let mut state = lock(&self.state);
        if state.profile == Profile::Offline {
            return Err(RequestError::Offline);
        }
        if state.scope.is_none() {
            return Err(RequestError::Stale);
        }
        if fields.image.is_some() && !allow_image {
            return Err(RequestError::ImageConsent);
        }
        let wire = fields.encode(provider)?;
        let generation = state
            .generation
            .get_or_insert_with(|| {
                Arc::new(Mutex::new(Generation {
                    cancel: Cancellation::default(),
                    abort: watch::channel(false).0,
                    in_flight: false,
                }))
            })
            .clone();
        Ok(Preview {
            provider,
            fields,
            wire,
            generation,
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Flight(Arc<Mutex<Generation>>);

impl Drop for Flight {
    fn drop(&mut self) {
        lock(&self.0).in_flight = false;
    }
}

pub struct Client<C> {
    credentials: C,
    transport: Transport,
    ledger: Ledger,
}

impl<C: Credentials> Client<C> {
    pub fn new(credentials: C, ledger: Ledger) -> Self {
        Self {
            credentials,
            transport: Transport::default(),
            ledger,
        }
    }

    pub fn call(
        &self,
        preview: Preview,
        day: u64,
        task: u64,
        caps: Caps,
        timeout: Duration,
    ) -> Result<Decision, RequestError> {
        if preview.provider == Provider::LunaFixture {
            return Err(Error::Unavailable.into());
        }
        self.call_with(
            preview,
            day,
            task,
            caps,
            timeout,
            |provider, wire, budget, abort| {
                let key = self.credentials.key(provider)?;
                self.transport.send(provider, &key, wire, budget, abort)
            },
        )
    }

    /// Replays a labeled wire response through the same admission and accounting path.
    /// Does not look up credentials or access the transport.
    pub fn replay_fixture(
        &self,
        preview: Preview,
        day: u64,
        task: u64,
        caps: Caps,
        response: &[u8],
    ) -> Result<Decision, RequestError> {
        if response.len() > 256 * 1024 {
            return Err(Error::InvalidResponse.into());
        }
        self.call_with(
            preview,
            day,
            task,
            caps,
            Duration::from_secs(1),
            |provider, _, budget, _| match provider {
                Provider::Jev => crate::protocol::jev(response),
                Provider::OpenAi => crate::protocol::openai(response, || check(budget)),
                Provider::LunaFixture => crate::protocol::luna(response),
            },
        )
    }

    fn call_with(
        &self,
        preview: Preview,
        day: u64,
        task: u64,
        caps: Caps,
        timeout: Duration,
        send: impl FnOnce(Provider, &[u8], &Budget, watch::Receiver<bool>) -> Result<Reply, Error>,
    ) -> Result<Decision, RequestError> {
        let (budget, abort) = {
            let mut generation = lock(&preview.generation);
            let budget = Budget {
                deadline: Instant::now() + timeout.min(Duration::from_secs(25)),
                cancellation: generation.cancel.clone(),
            };
            check(&budget)?;
            if generation.in_flight {
                return Err(RequestError::Busy);
            }
            generation.in_flight = true;
            (budget, generation.abort.subscribe())
        };
        let _flight = Flight(preview.generation.clone());
        let (rate, ceiling) = preview.pricing();
        let mut reservation = self.ledger.reserve(day, task, Some(rate), ceiling, caps)?;
        check(&budget)?;
        reservation.mark_sent();
        let reply = send(preview.provider, &preview.wire, &budget, abort);
        match reply {
            Ok(reply) => {
                if let Some(credits) = reply.credits.filter(|_| preview.provider == Provider::Jev) {
                    reservation.reconcile_credits(credits)?;
                } else if let Some(usage) =
                    reply.usage.filter(|_| preview.provider != Provider::Jev)
                {
                    reservation.reconcile(usage)?;
                }
                check(&budget)?;
                Ok(preview.fields.decision(&reply.choice?)?)
            }
            Err(error @ (Error::CredentialUnavailable | Error::HttpStatus { status: 401, .. })) => {
                reservation.release_without_charge()?;
                Err(error.into())
            }
            Err(error @ Error::HttpStatus { .. }) => Err(error.into()),
            Err(error) => {
                check(&budget)?;
                Err(error.into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use piplo_models::CandidateId;
    use piplo_perception::Window;
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };

    const SCOPE: Scope = Scope {
        window: Window {
            pid: 1,
            process_started: 1,
            id: 1,
        },
        generation: 1,
    };
    const CAPS: Caps = Caps {
        per_task: 20_000_000,
        daily: 40_000_000,
    };
    const TIMEOUT: Duration = Duration::from_secs(1);

    fn fields() -> Fields {
        Fields {
            request: "Find the report for the final month".into(),
            candidates: vec![(CandidateId(1), "December report".into())],
            image: None,
        }
    }

    #[test]
    fn offline_and_changed_context_never_reach_transport() {
        let session = Session::default();
        assert!(matches!(
            session.preview(Provider::Jev, fields(), false),
            Err(RequestError::Offline)
        ));
        session.set_context(Profile::Hybrid, SCOPE);
        let preview = session.preview(Provider::Jev, fields(), false).unwrap();
        session.set_context(Profile::Offline, SCOPE);
        let ledger = Ledger::default();
        let client = Client::new(crate::Keychain, ledger.clone());
        assert_eq!(
            client.call_with(preview, 1, 1, CAPS, TIMEOUT, |_, _, _, _| panic!(
                "transport called"
            )),
            Err(Error::Canceled.into())
        );
        assert_eq!(
            ledger.day(1, Unit::MicroCredit).unwrap(),
            Default::default()
        );
    }

    #[test]
    fn jev_unauthorized_response_is_prompt_and_releases_the_durable_reservation() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let session = Session::default();
        session.set_context(Profile::Hybrid, SCOPE);
        let preview = session.preview(Provider::Jev, fields(), false).unwrap();
        let ledger = Ledger::open(std::path::Path::new(":memory:")).unwrap();
        let client = Client::new(crate::Keychain, ledger.clone());
        let (finished, keep_open) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(TIMEOUT)).unwrap();
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    socket.read_exact(&mut byte).unwrap();
                    header.push(byte[0]);
                }
                socket.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: 1000\r\n\r\n{\"code\":-1,\"message\":\"Invalid API key.\"}").unwrap();
                keep_open.recv_timeout(Duration::from_secs(3)).unwrap();
            });
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let http = reqwest::Client::builder().no_proxy().build().unwrap();
            let result = client.call_with(preview, 1, 1, CAPS, TIMEOUT, |provider, _, _, abort| {
                runtime.block_on(crate::transport::abortable(
                    abort,
                    TIMEOUT,
                    crate::transport::read_response(provider, http.post(url)),
                ))?;
                panic!("401 must reject before reading a complete body");
            });
            finished.send(()).unwrap();
            let error = result.unwrap_err();
            assert_eq!(
                error,
                Error::HttpStatus {
                    provider: Provider::Jev,
                    status: 401
                }
                .into()
            );
            assert_eq!(error.to_string(), "Jev rejected the API key (401)");
        });
        assert_eq!(
            ledger.day(1, Unit::MicroCredit).unwrap(),
            Default::default()
        );
    }

    #[test]
    fn concurrent_duplicate_is_collapsed_and_late_reply_cannot_propose() {
        let session = Session::default();
        session.set_context(Profile::Cloud, SCOPE);
        let preview = || session.preview(Provider::Jev, fields(), false).unwrap();
        let ledger = Ledger::default();
        let client = Client::new(crate::Keychain, ledger.clone());
        let admitted = AtomicUsize::new(0);
        let gate = Barrier::new(2);
        std::thread::scope(|scope| {
            let request = scope.spawn(|| {
                client.call_with(preview(), 1, 1, CAPS, TIMEOUT, |_, _, _, _| {
                    admitted.fetch_add(1, Ordering::Relaxed);
                    gate.wait();
                    gate.wait();
                    Ok(Reply {
                        choice: Ok("candidate_1".into()),
                        usage: None,
                        credits: Some(1),
                    })
                })
            });
            gate.wait();
            assert_eq!(
                client.call_with(preview(), 1, 1, CAPS, TIMEOUT, |_, _, _, _| panic!(
                    "duplicate sent"
                )),
                Err(RequestError::Busy)
            );
            session.stop();
            gate.wait();
            assert_eq!(request.join().unwrap(), Err(Error::Canceled.into()));
        });
        assert_eq!(admitted.load(Ordering::Relaxed), 1);
        assert_eq!(
            ledger.day(1, Unit::MicroCredit).unwrap().provider,
            1_000_000
        );
    }
}
