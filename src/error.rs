use std::error::Error as StdError;
use std::fmt;

/// What went wrong in a request to Up, as [`Error::kind`] gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// Up refused the token, answering 401.
    TokenRefused,
    /// Up answered with a status other than success, which [`Error::status`]
    /// gives.
    Status,
    /// Up did not answer: the connection failed, broke off or timed out.
    Unreachable,
    /// Up's answer was not JSON.
    NotJson,
    /// Up's answer was larger than the client reads.
    TooLarge,
    /// Up's answer differs from its published API at the path the message
    /// names.
    Unexpected,
    /// A page's next link pointed at another origin, so nothing was sent
    /// there.
    OffHost,
    /// A listing ran past the most pages the client reads.
    TooManyPages,
}

/// A request Up refused or never answered.
///
/// Its message names a status, a host or a path in Up's answer, and never a
/// value from the answer or the token, so it is safe to log.
pub struct Error {
    kind: ErrorKind,
    status: Option<u16>,
    message: String,
    source: Option<Box<dyn StdError + Send + Sync>>,
}

impl Error {
    fn new(kind: ErrorKind, message: String) -> Self {
        Error {
            kind,
            status: None,
            message,
            source: None,
        }
    }

    pub(crate) fn token_refused() -> Self {
        Error {
            status: Some(401),
            ..Error::new(ErrorKind::TokenRefused, "Up refused the token".into())
        }
    }

    pub(crate) fn status_of(status: u16) -> Self {
        Error {
            status: Some(status),
            ..Error::new(ErrorKind::Status, format!("Up answered {status}"))
        }
    }

    pub(crate) fn unreachable(reason: &str, source: impl StdError + Send + Sync + 'static) -> Self {
        Error {
            source: Some(Box::new(source)),
            ..Error::new(
                ErrorKind::Unreachable,
                format!("Up did not answer ({reason})"),
            )
        }
    }

    pub(crate) fn not_json(path: &str) -> Self {
        Error::new(
            ErrorKind::NotJson,
            format!("Up's answer to {path} was not JSON"),
        )
    }

    pub(crate) fn too_large(path: &str, limit: u64) -> Self {
        Error::new(
            ErrorKind::TooLarge,
            format!("Up's answer to {path} was larger than {} MiB", limit >> 20),
        )
    }

    pub(crate) fn unexpected(at: String) -> Self {
        Error::new(
            ErrorKind::Unexpected,
            format!("Up's answer differs from its published API at {at}"),
        )
    }

    pub(crate) fn off_host(host: &str) -> Self {
        Error::new(
            ErrorKind::OffHost,
            format!("Up's answer pointed at another host, {host}, so nothing was sent there"),
        )
    }

    pub(crate) fn too_many_pages(path: &str, pages: u32) -> Self {
        Error::new(
            ErrorKind::TooManyPages,
            format!("Up's listing of {path} ran past {pages} pages"),
        )
    }

    /// What went wrong.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The status Up answered with, when it answered.
    pub fn status(&self) -> Option<u16> {
        self.status
    }

    /// Whether a later request may succeed: Up did not answer, asked the
    /// client to slow down (429) or failed on its side (5xx). The client has
    /// already tried as often as it was built to by then.
    pub fn is_transient(&self) -> bool {
        match self.kind {
            ErrorKind::Unreachable => true,
            ErrorKind::Status => self.status.is_some_and(|s| s == 429 || s >= 500),
            _ => false,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Error")
            .field("kind", &self.kind)
            .field("status", &self.status)
            .field("message", &self.message)
            .finish_non_exhaustive()
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source
            .as_deref()
            .map(|e| e as &(dyn StdError + 'static))
    }
}
