//! Crate-wide error type.

use thiserror::Error;

/// All errors surfaced by the LLM clients.
#[derive(Debug, Error)]
pub enum Error {
    /// HTTP request failed (network, TLS, timeout).
    #[error("HTTP error talking to {provider}: {source}")]
    Http {
        /// Provider name, for context.
        provider: &'static str,
        /// Underlying reqwest error.
        #[source]
        source: reqwest::Error,
    },

    /// Provider returned a non-2xx status. Body included for diagnosis.
    #[error("{provider} returned HTTP {status}: {body}")]
    Api {
        /// Provider name.
        provider: &'static str,
        /// HTTP status code.
        status: u16,
        /// Truncated response body.
        body: String,
    },

    /// Provider response wasn't shaped how we expected (missing field,
    /// unexpected JSON layout).
    #[error("{provider} returned a malformed response: {reason}")]
    BadResponse {
        /// Provider name.
        provider: &'static str,
        /// Human-readable description of what was wrong.
        reason: String,
    },

    /// The answer reached the token limit, so its end is missing.
    #[error("{0} cut off the translation at the token limit")]
    Truncated(&'static str),

    /// The model or its safety filter declined to translate the text.
    #[error("{0} declined to translate the text")]
    Refused(&'static str),

    /// The answer has no text although the source does.
    #[error("{0} returned an empty translation")]
    Empty(&'static str),

    /// The answer is far longer than a translation can be. A small model tends to
    /// ask for the text if that is just one word.
    #[error("{provider} did not translate the text but answered: {answer}")]
    NotATranslation {
        /// Provider name.
        provider: &'static str,
        /// The beginning of the answer.
        answer: String,
    },

    /// Caller asked for translation but no providers were configured.
    #[error("no providers configured — call add_provider() first")]
    NoProviders,

    /// All configured providers failed in turn; the last error is bubbled
    /// up here for convenience.
    #[error("all providers failed; last error: {last}")]
    AllProvidersFailed {
        /// Last error from the chain.
        last: Box<Error>,
    },

    /// Configuration was missing a required field.
    #[error("invalid provider config: {0}")]
    Config(String),

    /// JSON serialization / parse failure.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// Generic I/O (rare; some providers need filesystem-y things).
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl Error {
    /// Whether the error is about this one text, so that others may still work.
    /// Otherwise it is about the service: no connection, no quota, a wrong key.
    pub fn is_about_text(&self) -> bool {
        match self {
            Error::Truncated(_)
            | Error::Refused(_)
            | Error::Empty(_)
            | Error::NotATranslation { .. } => true,
            Error::AllProvidersFailed { last } => last.is_about_text(),
            _ => false,
        }
    }
}
