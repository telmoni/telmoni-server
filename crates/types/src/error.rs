//! What can go wrong, in words a person can be shown. The server maps each
//! variant to a status; the UI shows the message as it is, so every message
//! is a sentence, capital to full stop.

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Nobody is signed in.
    #[error("Sign in to continue.")]
    Unauthenticated,
    /// Signed in, but not allowed to do this.
    #[error("{0}")]
    Forbidden(String),
    /// Their role allows it, and the deployment keeps the workspace from writes.
    #[error("{0}")]
    Restricted(String),
    /// No such thing, or none this person may know about. The two look alike
    /// on purpose: a refusal must not confirm that a workspace exists.
    #[error("Not found.")]
    NotFound,
    #[error("This resource was not found.")]
    ResourceNotFound,
    #[error("The feed changed. Read it again.")]
    FeedChanged,
    /// The input is not acceptable; the message says what to change.
    #[error("{0}")]
    Invalid(String),
    /// The input collides with something that exists.
    #[error("{0}")]
    Conflict(String),
    /// Our fault. The detail is logged, never shown.
    #[error("Something went wrong on our side.")]
    Internal,
}

/// Text that names none of a type's values (a stored role, an audit action).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a name this type has")]
pub struct Unknown;

impl Error {
    /// Which variant, for a log line: a message may quote a name.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Unauthenticated => "unauthenticated",
            Self::Forbidden(_) => "forbidden",
            Self::Restricted(_) => "workspace_restricted",
            Self::ResourceNotFound => "resource_not_found",
            Self::FeedChanged => "feed_changed",
            Self::NotFound => "not_found",
            Self::Invalid(_) => "invalid",
            Self::Conflict(_) => "conflict",
            Self::Internal => "internal",
        }
    }
}
