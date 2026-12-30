//! Error types for `notchi-lyrics` (zero external derive crate required).

use std::fmt;

/// Errors returned by [`crate::http::HttpTransport`] implementations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpError {
    /// Request exceeded the configured timeout.
    Timeout,
    /// Destination URL failed HTTPS / allowlist / redirect security checks.
    BlockedUrl(String),
    /// Server attempted an unsupported or disallowed redirect (e.g., TimedText).
    RedirectBlocked(String),
    /// Response body exceeded `max_bytes`.
    BodyTooLarge,
    /// Transport-level network or TLS failure.
    Network(String),
    /// Response body was invalid UTF-8 when strict decoding was required.
    InvalidEncoding(String),
    /// Miscellaneous transport failure.
    Other(String),
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout => f.write_str("HTTP request timed out"),
            Self::BlockedUrl(msg) => write!(f, "blocked URL: {msg}"),
            Self::RedirectBlocked(msg) => write!(f, "blocked redirect: {msg}"),
            Self::BodyTooLarge => f.write_str("HTTP response body exceeded size limit"),
            Self::Network(msg) => write!(f, "network error: {msg}"),
            Self::InvalidEncoding(msg) => write!(f, "invalid response encoding: {msg}"),
            Self::Other(msg) => write!(f, "HTTP error: {msg}"),
        }
    }
}

impl std::error::Error for HttpError {}

/// Errors returned by disk cache operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CacheError {
    /// Underlying filesystem I/O failure.
    Io(String),
    /// JSON serialization or deserialization error.
    Serialization(String),
    /// Supplied cache key was empty or contained invalid characters.
    InvalidKey(String),
}

impl fmt::Display for CacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "cache I/O error: {msg}"),
            Self::Serialization(msg) => write!(f, "cache serialization error: {msg}"),
            Self::InvalidKey(msg) => write!(f, "invalid cache key: {msg}"),
        }
    }
}

impl std::error::Error for CacheError {}

/// Errors returned by lyrics/caption parsers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// Payload exceeded `MAX_LYRICS_BYTES`.
    InputTooLarge,
    /// Response body was empty or malformed.
    Malformed(String),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge => f.write_str("lyrics payload exceeded maximum size"),
            Self::Malformed(msg) => write!(f, "malformed lyrics payload: {msg}"),
        }
    }
}

impl std::error::Error for ParseError {}

/// Top-level error enum for `notchi-lyrics` operations.
#[derive(Clone, Debug, PartialEq)]
pub enum LyricsError {
    /// Transport error.
    Http(HttpError),
    /// Cache error.
    Cache(CacheError),
    /// Parser error.
    Parse(ParseError),
    /// Remote endpoint returned an unexpected non-2xx HTTP status.
    UnexpectedStatus(u16),
    /// Provider circuit breaker is currently open.
    CircuitOpen {
        /// Remaining seconds until the next probe is allowed.
        retry_after_s: f64,
    },
    /// Lookup is blocked by the negative-lookup debounce window.
    Debounced,
    /// Feature is disabled in `LyricsConfig`.
    Disabled(&'static str),
}

impl From<HttpError> for LyricsError {
    fn from(value: HttpError) -> Self {
        Self::Http(value)
    }
}

impl From<CacheError> for LyricsError {
    fn from(value: CacheError) -> Self {
        Self::Cache(value)
    }
}

impl From<ParseError> for LyricsError {
    fn from(value: ParseError) -> Self {
        Self::Parse(value)
    }
}

impl fmt::Display for LyricsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(err) => err.fmt(f),
            Self::Cache(err) => err.fmt(f),
            Self::Parse(err) => err.fmt(f),
            Self::UnexpectedStatus(code) => write!(f, "unexpected HTTP status {code}"),
            Self::CircuitOpen { retry_after_s } => {
                write!(f, "provider circuit open for {retry_after_s:.1}s")
            }
            Self::Debounced => f.write_str("lookup suppressed by debounce window"),
            Self::Disabled(name) => write!(f, "lyrics feature disabled: {name}"),
        }
    }
}

impl std::error::Error for LyricsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Http(err) => Some(err),
            Self::Cache(err) => Some(err),
            Self::Parse(err) => Some(err),
            _ => None,
        }
    }
}
