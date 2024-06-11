//! Error handling facilities

use std::{fmt, iter};

use thiserror::Error;

/// Wraps any [`Error`][e] type so that [`Display`][d] includes its [sources][s]
///
/// [e]: std::error::Error
/// [d]: fmt::Display
/// [s]: std::error::Error::source
pub struct Chain<'a>(pub &'a dyn std::error::Error);

impl fmt::Display for Chain<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)?;

        let mut source = self.0.source();

        source
            .into_iter()
            .chain(iter::from_fn(|| {
                source = source.and_then(std::error::Error::source);
                source
            }))
            .try_for_each(|source| write!(f, ": {source}"))
    }
}

/// Top-level errors
// Missing docs are allowed here since that kind of information should be
// encoded in the error messages themselves anyway.
#[allow(missing_docs)]
#[derive(Error, Debug)]
pub enum CliError {
    #[error(
        "the `CONDUIT_CONFIG` environment variable must either be set to a configuration file path \
        or set to an empty string to force configuration through environment variables"
    )]
    ConfigPathUnset,

    #[error("invalid configuration")]
    ConfigInvalid(#[from] figment::Error),

    // Upstream's documentation on what this error means is very sparse
    #[error("opentelemetry error")]
    Otel(#[from] opentelemetry::trace::TraceError),

    #[error("invalid log filter syntax")]
    EnvFilter(#[from] tracing_subscriber::filter::ParseError),

    #[error("failed to install global default tracing subscriber")]
    SetSubscriber(#[from] tracing::subscriber::SetGlobalDefaultError),

    // Upstream's documentation on what this error means is very sparse
    #[error("tracing_flame error")]
    TracingFlame(#[from] tracing_flame::Error),

    #[error("failed to load or create the database")]
    DatabaseError(#[source] crate::utils::error::Error),

    #[error("failed to serve requests")]
    Serve(#[source] std::io::Error),
}
