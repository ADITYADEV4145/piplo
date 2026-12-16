use crate::{
    Error, Provider,
    protocol::{self, Reply},
};
use piplo_models::{Budget, ModelError};
use reqwest::header::HeaderValue;
use std::{
    future::Future,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use tokio::{runtime::Runtime, sync::watch};
use zeroize::Zeroizing;

pub trait Credentials {
    fn key(&self, provider: Provider) -> Result<Vec<u8>, Error>;
}

pub struct Keychain;

#[derive(Clone)]
pub struct OpenAiCredential(Arc<Zeroizing<Vec<u8>>>);

impl OpenAiCredential {
    #[cfg(target_os = "macos")]
    pub fn load() -> Result<Self, i32> {
        Keychain
            .key_with_status(Provider::OpenAi)
            .map(|key| Self(Arc::new(Zeroizing::new(key))))
    }

    pub fn authorization(&self) -> Result<Zeroizing<String>, Error> {
        authorization(self.bytes())
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        self.0.as_slice()
    }
}

fn authorization(key: &[u8]) -> Result<Zeroizing<String>, Error> {
    let key = std::str::from_utf8(key).map_err(|_| Error::CredentialUnavailable)?;
    if key.is_empty() || key.len() > 1024 || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(Error::CredentialUnavailable);
    }
    Ok(Zeroizing::new(format!("Bearer {key}")))
}

impl Keychain {
    #[cfg(target_os = "macos")]
    pub fn key_with_status(&self, provider: Provider) -> Result<Vec<u8>, i32> {
        let account = match provider {
            Provider::Jev => "jev",
            Provider::OpenAi => "openai",
            Provider::LunaFixture => return Err(-25300),
        };
        security_framework::passwords::get_generic_password("org.piplo.inference", account)
            .map_err(|error| error.code())
    }
}

impl Credentials for Keychain {
    fn key(&self, provider: Provider) -> Result<Vec<u8>, Error> {
        #[cfg(target_os = "macos")]
        {
            self.key_with_status(provider)
                .map_err(|_| Error::CredentialUnavailable)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = provider;
            Err(Error::CredentialUnavailable)
        }
    }
}

#[derive(Default)]
pub struct Transport {
    engine: OnceLock<Result<(Runtime, reqwest::Client), Error>>,
}

pub(crate) struct Exchange {
    pub status: u16,
    pub body: Vec<u8>,
    pub first_byte: Option<Duration>,
}

pub(crate) fn check(budget: &Budget) -> Result<(), Error> {
    budget.check().map_err(|e| match e {
        ModelError::Deadline => Error::Deadline,
        _ => Error::Canceled,
    })
}

impl Transport {
    pub(crate) fn send(
        &self,
        provider: Provider,
        key: &[u8],
        body: &[u8],
        budget: &Budget,
        abort: watch::Receiver<bool>,
    ) -> Result<Reply, Error> {
        let Exchange { body, .. } = self.send_raw(provider, key, body, budget, abort, false)?;
        match provider {
            Provider::Jev => protocol::jev(body.as_slice()),
            Provider::OpenAi => protocol::openai(body.as_slice(), || check(budget)),
            Provider::LunaFixture => Err(Error::Unavailable),
        }
    }

    pub(crate) fn send_raw(
        &self,
        provider: Provider,
        key: &[u8],
        body: &[u8],
        budget: &Budget,
        abort: watch::Receiver<bool>,
        inspect_error_body: bool,
    ) -> Result<Exchange, Error> {
        check(budget)?;
        let auth = authorization(key)?;
        let mut authorization =
            HeaderValue::from_str(&auth).map_err(|_| Error::CredentialUnavailable)?;
        authorization.set_sensitive(true);
        let (runtime, client) = self
            .engine
            .get_or_init(|| {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .enable_all()
                    .build()
                    .map_err(|_| Error::Unavailable)?;
                let client = reqwest::Client::builder()
                    .https_only(true)
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .retry(reqwest::retry::never())
                    .build()
                    .map_err(|_| Error::Unavailable)?;
                Ok((runtime, client))
            })
            .as_ref()
            .map_err(|error| *error)?;
        let remaining = budget.deadline.saturating_duration_since(Instant::now());
        let request = client
            .post(provider.destination())
            .header("authorization", authorization)
            .header("content-type", "application/json")
            .body(body.to_vec());
        let body = runtime.block_on(abortable(
            abort,
            remaining,
            read_exchange(request, (!inspect_error_body).then_some(provider)),
        ))?;
        check(budget)?;
        Ok(body)
    }
}

pub(crate) async fn abortable<T>(
    mut abort: watch::Receiver<bool>,
    remaining: Duration,
    request: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    tokio::select! {
        biased;
        _ = abort.wait_for(|stopped| *stopped) => Err(Error::Canceled),
        result = tokio::time::timeout(remaining, request) => result.map_err(|_| Error::Deadline)?,
    }
}

#[cfg(test)]
pub(crate) async fn read_response(
    provider: Provider,
    request: reqwest::RequestBuilder,
) -> Result<Vec<u8>, Error> {
    read_exchange(request, Some(provider))
        .await
        .map(|exchange| exchange.body)
}

async fn read_exchange(
    request: reqwest::RequestBuilder,
    check_provider: Option<Provider>,
) -> Result<Exchange, Error> {
    let started = Instant::now();
    let mut response = request.send().await.map_err(|_| Error::Unavailable)?;
    let status = response.status().as_u16();
    if let Some(provider) = check_provider {
        check_status(provider, status)?;
    }
    let mut bytes = Vec::new();
    let mut first_byte = None;
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Truncated)? {
        if !chunk.is_empty() && first_byte.is_none() {
            first_byte = Some(started.elapsed());
        }
        if bytes.len().saturating_add(chunk.len()) > 256 * 1024 {
            return Err(Error::InvalidResponse);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Exchange {
        status,
        body: bytes,
        first_byte,
    })
}

pub(crate) fn check_status(provider: Provider, status: u16) -> Result<(), Error> {
    match status {
        200 => Ok(()),
        _ => Err(Error::HttpStatus { provider, status }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn cancellation_closes_active_http_response() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (stop, abort) = watch::channel(false);
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                socket.read_exact(&mut byte).unwrap();
                header.push(byte[0]);
            }
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\npartial")
                .unwrap();
            stop.send_replace(true);
            match socket.read(&mut [0]) {
                Ok(0) => (),
                Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => (),
                other => panic!("expected canceled transport to close the socket; got {other:?}"),
            }
        });
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        assert_eq!(
            runtime.block_on(abortable(
                abort,
                Duration::from_secs(5),
                read_response(Provider::Jev, client.get(url))
            )),
            Err(Error::Canceled)
        );
        server.join().unwrap();
    }

    #[test]
    fn status_errors_are_classified_without_provider_bodies() {
        for status in [307, 401, 429, 502] {
            assert_eq!(
                check_status(Provider::Jev, status),
                Err(Error::HttpStatus {
                    provider: Provider::Jev,
                    status
                })
            );
        }
        assert_eq!(check_status(Provider::Jev, 200), Ok(()));
    }

    #[test]
    fn dependency_wire_tracing_is_disabled_even_in_debug_builds() {
        assert!(log::STATIC_MAX_LEVEL < log::LevelFilter::Trace);
    }
}
