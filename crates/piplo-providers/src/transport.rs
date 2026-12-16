use crate::{
    Error, Provider,
    protocol::{self, Reply},
};
use piplo_models::{Budget, ModelError};
use std::{
    io::BufReader,
    sync::Arc,
    time::{Duration, Instant},
};
use ureq::{http::HeaderValue, tls::TlsConfig};

pub trait Credentials {
    fn key(&self, provider: Provider) -> Result<Vec<u8>, Error>;
}

pub struct Keychain;

impl Credentials for Keychain {
    fn key(&self, provider: Provider) -> Result<Vec<u8>, Error> {
        #[cfg(target_os = "macos")]
        {
            let account = match provider {
                Provider::Jev => "jev",
                Provider::OpenAi => "openai",
            };
            return security_framework::passwords::get_generic_password(
                "org.piplo.inference",
                account,
            )
            .map_err(|_| Error::CredentialUnavailable);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = provider;
            Err(Error::CredentialUnavailable)
        }
    }
}

pub struct Transport {
    agent: ureq::Agent,
}

impl Default for Transport {
    #[allow(
        deprecated,
        reason = "ring provides portable TLS without a native AWS-LC build"
    )]
    fn default() -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(true)
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(25)))
            .tls_config(
                TlsConfig::builder()
                    .unversioned_rustls_crypto_provider(Arc::new(
                        rustls::crypto::ring::default_provider(),
                    ))
                    .build(),
            )
            .build();
        Self {
            agent: config.into(),
        }
    }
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
    ) -> Result<Reply, Error> {
        check(budget)?;
        let key = std::str::from_utf8(key).map_err(|_| Error::CredentialUnavailable)?;
        if key.is_empty() || key.len() > 1024 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::CredentialUnavailable);
        }
        let mut authorization = HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|_| Error::CredentialUnavailable)?;
        authorization.set_sensitive(true);
        let remaining = budget.deadline.saturating_duration_since(Instant::now());
        let response = self
            .agent
            .post(provider.destination())
            .header("authorization", authorization)
            .header("content-type", "application/json")
            .header("accept-encoding", "identity")
            .config()
            .timeout_global(Some(remaining.min(Duration::from_secs(25))))
            .build()
            .send(body)
            .map_err(|err| match err {
                ureq::Error::Timeout(_) => Error::Deadline,
                _ => Error::Unavailable,
            })?;
        check(budget)?;
        check_status(response.status().as_u16())?;
        let reader = BufReader::new(
            response
                .into_body()
                .into_with_config()
                .limit(256 * 1024)
                .reader(),
        );
        match provider {
            Provider::Jev => protocol::jev(reader),
            Provider::OpenAi => protocol::openai(reader, || check(budget)),
        }
    }
}

fn check_status(status: u16) -> Result<(), Error> {
    match status {
        200 => Ok(()),
        429 => Err(Error::RateLimited),
        _ => Err(Error::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_errors_are_classified_without_provider_bodies() {
        assert_eq!(check_status(429), Err(Error::RateLimited));
        assert_eq!(check_status(307), Err(Error::Unavailable));
        assert_eq!(check_status(401), Err(Error::Unavailable));
        assert_eq!(check_status(200), Ok(()));
    }

    #[test]
    fn dependency_wire_tracing_is_disabled_even_in_debug_builds() {
        assert!(log::STATIC_MAX_LEVEL < log::LevelFilter::Trace);
    }
}
