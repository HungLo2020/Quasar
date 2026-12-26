use std::{fmt, io};

/// Why a request failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum HttpError {
    /// The address or a header can't be used.
    BadRequest(String),
    /// There is no such server, or it can't be reached.
    Unreachable(String),
    /// The server couldn't prove who it is, or speaks no TLS that is safe.
    NotSecure(String),
    /// The server answered with a status other than 200 to 299, such as 404.
    Status(u16),
    /// The connection broke before everything arrived.
    Interrupted(String),
    /// The server was silent for too long, or the time limit is over.
    TimedOut,
    /// The server sent the request on too often, or from HTTPS to HTTP.
    BadRedirect,
    /// It is larger than the request allows.
    TooLarge,
    /// The contents are not the expected ones.
    WrongChecksum,
    /// It was [cancelled](crate::Transfer::cancel).
    Cancelled,
    /// The file couldn't be written.
    File(io::Error),
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest(why) => write!(f, "bad request: {why}"),
            Self::Unreachable(why) => write!(f, "can't reach the server: {why}"),
            Self::NotSecure(why) => write!(f, "no secure connection: {why}"),
            Self::Status(status) => write!(f, "the server answered with status {status}"),
            Self::Interrupted(why) => write!(f, "the connection broke: {why}"),
            Self::TimedOut => f.write_str("the server took too long"),
            Self::BadRedirect => {
                f.write_str("the server sent the request on too often or unsafely")
            }
            Self::TooLarge => f.write_str("larger than allowed"),
            Self::WrongChecksum => f.write_str("the contents are not the expected ones"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::File(error) => write!(f, "can't write the file: {error}"),
        }
    }
}

impl std::error::Error for HttpError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::File(error) => Some(error),
            _ => None,
        }
    }
}

impl HttpError {
    /// An error before the answer was there.
    pub(crate) fn of_request(error: ureq::Error) -> Self {
        use ureq::Error as E;
        match error {
            E::StatusCode(status) => Self::Status(status),
            E::Http(e) => Self::BadRequest(e.to_string()),
            E::BadUri(e) => Self::BadRequest(e),
            E::RequireHttpsOnly(_) | E::TooManyRedirects | E::RedirectFailed => Self::BadRedirect,
            E::HostNotFound => Self::Unreachable("no server with this name".into()),
            E::ConnectionFailed | E::InvalidProxyUrl | E::ConnectProxyFailed(_) => {
                Self::Unreachable(error.to_string())
            }
            E::Io(e) => Self::of_connecting(e),
            error => Self::of_any(error),
        }
    }

    fn of_connecting(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::InvalidData => Self::NotSecure(error.to_string()),
            io::ErrorKind::ConnectionRefused
            | io::ErrorKind::HostUnreachable
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::AddrNotAvailable => Self::Unreachable(error.to_string()),
            _ => Self::of_reading(error),
        }
    }

    /// An error while the contents arrive.
    pub(crate) fn of_reading(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::TimedOut {
            return Self::TimedOut;
        }
        match error.downcast::<ureq::Error>() {
            Ok(error) => Self::of_any(error),
            Err(error) => Self::Interrupted(error.to_string()),
        }
    }

    fn of_any(error: ureq::Error) -> Self {
        use ureq::Error as E;
        match error {
            E::Timeout(_) => Self::TimedOut,
            E::Tls(_) | E::Rustls(_) => Self::NotSecure(error.to_string()),
            error => Self::Interrupted(error.to_string()),
        }
    }
}
