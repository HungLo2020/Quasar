#![doc = include_str!("../README.md")]
mod error;
mod transfer;
pub use error::HttpError;
pub use quasar_tls::{Certificates, Trust};
pub use transfer::{Progress, Transfer};

use std::fmt;
use std::path::Path;
use std::time::Duration;
use ureq::tls::{Certificate, RootCerts, TlsConfig};

/// Settings of an [`Http`].
#[derive(Clone, Debug)]
pub struct HttpConfig {
    /// Which servers count as genuine over HTTPS.
    pub trust: Trust,
    /// How long finding and connecting to a server may take, each.
    pub connect_timeout: Duration,
    /// Give up on a server that sends nothing for this long.
    pub silence_timeout: Duration,
    /// How often a server may send a request on to another address.
    pub max_redirects: u32,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            trust: Trust::System,
            connect_timeout: Duration::from_secs(10),
            silence_timeout: Duration::from_secs(30),
            max_redirects: 8,
        }
    }
}

/// Starts requests. Make one and keep it, as it uses connections again.
/// Clones share them.
///
/// Like most programs it goes through the proxy that the environment
/// variables `HTTPS_PROXY`, `HTTP_PROXY` and `NO_PROXY` name, if any.
#[derive(Clone, Debug)]
pub struct Http(ureq::Agent);

impl Default for Http {
    fn default() -> Self {
        Self::new(HttpConfig::default())
    }
}

impl Http {
    pub fn new(config: HttpConfig) -> Self {
        let trust = match &config.trust {
            Trust::System => RootCerts::PlatformVerifier,
            Trust::Only(certificates) => certificates
                .iter()
                .map(|der| Certificate::from_der(der).to_owned())
                .into(),
        };
        let tls = TlsConfig::builder()
            .root_certs(trust)
            .unversioned_rustls_crypto_provider(quasar_tls::provider())
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .user_agent(concat!("quasar-http/", env!("CARGO_PKG_VERSION")))
            .max_redirects(config.max_redirects)
            .timeout_resolve(Some(config.connect_timeout))
            .timeout_connect(Some(config.connect_timeout))
            .timeout_recv_response(Some(config.silence_timeout))
            .timeout_per_read(Some(config.silence_timeout))
            .timeout_per_write(Some(config.silence_timeout))
            .build();
        Self(agent.into())
    }

    /// Gets something small into memory: [`Response::body`].
    pub fn fetch(&self, request: Request) -> Transfer {
        Transfer::start(self.0.clone(), request, None)
    }

    /// Gets a file. It is at `path` only once all of it arrived and was
    /// checked, and then replaces one that was there. Until then it is a
    /// temporary file in the same folder. After a crash,
    /// [`quasar_storage::remove_unfinished_saves`] deletes what is left.
    pub fn download(&self, request: Request, path: impl AsRef<Path>) -> Transfer {
        let path = path.as_ref().to_owned();
        Transfer::start(self.0.clone(), request, Some(path))
    }
}

/// What to get, and the limits for it.
#[derive(Clone)]
pub struct Request {
    url: String,
    headers: Vec<(String, String)>,
    max_size: u64,
    time_limit: Option<Duration>,
    checksum: Option<Checksum>,
}

impl Request {
    /// Something at an address that starts with `https://` or `http://`.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            headers: Vec::new(),
            max_size: 256 << 20,
            time_limit: None,
            checksum: None,
        }
    }

    /// Sends a header along. If the server sends the request on to another
    /// one, that gets it too, except `Authorization` and `Cookie`.
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// The most bytes to accept: 256 MB unless you say otherwise.
    pub fn max_size(mut self, bytes: u64) -> Self {
        self.max_size = bytes;
        self
    }

    /// How long all of it may take. There is no limit unless you set one,
    /// so a server that sends a little now and then can go on forever.
    pub fn time_limit(mut self, limit: Duration) -> Self {
        self.time_limit = Some(limit);
        self
    }

    /// What the contents have to add up to.
    pub fn checksum(mut self, checksum: Checksum) -> Self {
        self.checksum = Some(checksum);
        self
    }
}

impl fmt::Debug for Request {
    /// Leaves out the values of the headers, which may be passwords.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<_> = self.headers.iter().map(|(name, _)| name).collect();
        f.debug_struct("Request")
            .field("url", &self.url)
            .field("headers", &names)
            .field("max_size", &self.max_size)
            .field("time_limit", &self.time_limit)
            .field("checksum", &self.checksum)
            .finish()
    }
}

/// A number that tells whether contents are the right ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checksum {
    Sha256([u8; 32]),
    /// For servers that have nothing better. It shows damage, but somebody
    /// who tries can make two files with the same one.
    Sha1([u8; 20]),
}

impl Checksum {
    /// Reads one in hexadecimal, as it is usually written. Its length says
    /// which kind it is. `None` if it is neither.
    pub fn from_hex(text: &str) -> Option<Self> {
        fn bytes<const N: usize>(text: &str) -> Option<[u8; N]> {
            let mut out = [0; N];
            for (byte, pair) in out.iter_mut().zip(text.as_bytes().chunks(2)) {
                let digit = |at: usize| char::from(pair[at]).to_digit(16);
                *byte = (digit(0)? * 16 + digit(1)?) as u8;
            }
            Some(out)
        }
        match text.len() {
            64 => bytes(text).map(Self::Sha256),
            40 => bytes(text).map(Self::Sha1),
            _ => None,
        }
    }
}

/// The answer to a request that worked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    /// The HTTP status, from 200 to 299.
    pub status: u16,
    /// Names in lower case. Values that are not plain text are left out.
    pub headers: Vec<(String, String)>,
    /// How many bytes arrived.
    pub size: u64,
    /// The contents, if they were not [downloaded](Http::download) to a file.
    pub body: Vec<u8>,
}

impl Response {
    /// The first header with this name.
    pub fn header(&self, name: &str) -> Option<&str> {
        let mut all = self.headers.iter();
        let found = all.find(|(other, _)| other.eq_ignore_ascii_case(name));
        found.map(|(_, value)| value.as_str())
    }
}
