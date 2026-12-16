pub mod grounding;
pub mod ledger;
mod protocol;
pub mod realtime;
mod session;
mod sqlite;
mod transport;

pub use protocol::{Fields, Image, Provider};
pub use session::{Client, Preview, Profile, RequestError, Session};
pub use transport::{Credentials, Keychain, OpenAiCredential, Transport};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidInput,
    InvalidResponse,
    Truncated,
    Deadline,
    Canceled,
    HttpStatus { provider: Provider, status: u16 },
    CredentialUnavailable,
    Unavailable,
}
