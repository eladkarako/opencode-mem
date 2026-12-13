//! Structured errors and process exit codes.
//!
//! `anyhow` still carries the full context chain; every error may additionally
//! carry an [`AppError`] marker that maps a known root cause to a stable exit
//! code. Exit code `0` always means success and `1` remains the generic
//! failure code, matching conventional Unix behavior.
//!
//! # How classification works
//!
//! There is no single error enum. Code paths return plain `anyhow::Result` and
//! add context freely. When a failure reaches [`report`], [`classify`] walks the
//! whole context chain, newest to oldest:
//!
//! 1. the first [`AppError`] marker wins (it records the most specific intent);
//! 2. otherwise the chain is inspected for well-known source types —
//!    `rusqlite` → storage, `reqwest` → network, `serde_json` → validation,
//!    `io::ErrorKind::NotFound` → not found;
//! 3. anything else is [`ErrorKind::Generic`].
//!
//! This means `bail_config("...")` keeps exit code 3 even after a caller wraps
//! it with `.context("loading shards")`, and a raw SQLite failure still exits 4
//! even when the message is opaque.
//!
//! # JSON mode
//!
//! With `--json`, errors are printed to **stdout** as
//! `{"ok":false,"kind":"config","exitCode":3,"error":"..."}` so a pipeline can
//! parse both success and failure documents. Human mode prints the same text to
//! stderr plus a hint, keeping stdout empty for scripts.
//!
//! # Examples
//!
//! ```no_run
//! use opencode_mem::error::{app, classify, exit_code, ErrorKind};
//!
//! let error = app(ErrorKind::NotFound, "memory 'abc' does not exist");
//! assert_eq!(classify(&error), ErrorKind::NotFound);
//! assert_eq!(exit_code(&error), 5);
//! ```

use anyhow::{Error, Result};
use std::fmt;

/// Stable exit codes. Keep `0` and `1` reserved for success and unknown
/// failures; the other values are documented in `--help`.
///
/// # Examples
///
/// ```
/// use opencode_mem::error::ErrorKind;
///
/// assert_eq!(ErrorKind::Generic.exit_code(), 1);
/// assert_eq!(ErrorKind::Privacy.exit_code(), 8);
/// assert_eq!(ErrorKind::Validation.as_str(), "validation");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Generic,
    Usage,
    Config,
    Storage,
    NotFound,
    Network,
    Validation,
    Privacy,
}

impl ErrorKind {
    /// Process exit code for this kind.
    pub const fn exit_code(self) -> i32 {
        match self {
            ErrorKind::Generic => 1,
            ErrorKind::Usage => 2,
            ErrorKind::Config => 3,
            ErrorKind::Storage => 4,
            ErrorKind::NotFound => 5,
            ErrorKind::Network => 6,
            ErrorKind::Validation => 7,
            ErrorKind::Privacy => 8,
        }
    }

    /// Lowercase machine-readable name used in JSON and log lines.
    pub const fn as_str(self) -> &'static str {
        match self {
            ErrorKind::Generic => "generic",
            ErrorKind::Usage => "usage",
            ErrorKind::Config => "config",
            ErrorKind::Storage => "storage",
            ErrorKind::NotFound => "not-found",
            ErrorKind::Network => "network",
            ErrorKind::Validation => "validation",
            ErrorKind::Privacy => "privacy",
        }
    }

    /// One-line recovery suggestion printed after a human-mode error.
    pub const fn hint(self) -> &'static str {
        match self {
            ErrorKind::Generic => {
                "unexpected failure; re-run with --verbose for more context"
            }
            ErrorKind::Usage => {
                "check the command syntax with --help"
            }
            ErrorKind::Config => {
                "check the config file and OPENCODE_MEM_* path overrides"
            }
            ErrorKind::Storage => {
                "check storage permissions and the configured storage directory"
            }
            ErrorKind::NotFound => {
                "verify the id or file path exists"
            }
            ErrorKind::Network => {
                "check the embedding/LLM endpoint and network access"
            }
            ErrorKind::Validation => {
                "correct the input value and retry"
            }
            ErrorKind::Privacy => {
                "the input was fully private or redacted to nothing"
            }
        }
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(
        &self,
        formatter: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Marker error carrying a known root cause.
///
/// It is attached to an `anyhow` chain with [`app`] (for a new error) or
/// [`context`] (for a context wrapper). The message is what the user sees; the
/// kind is only used for classification.
#[derive(Debug)]
pub struct AppError {
    kind: ErrorKind,
    message: String,
}

impl AppError {
    /// Build a marker with an explicit kind.
    pub fn new(
        kind: ErrorKind,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// The classified kind.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }
}

impl fmt::Display for AppError {
    fn fmt(
        &self,
        formatter: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for AppError {}

/// Create an `anyhow` error with a classified root cause.
pub fn app(
    kind: ErrorKind,
    message: impl Into<String>,
) -> Error {
    Error::new(AppError::new(kind, message))
}

/// Context object for `.with_context(...)` that preserves the root cause.
pub fn context(
    kind: ErrorKind,
    message: impl Into<String>,
) -> AppError {
    AppError::new(kind, message)
}

pub fn bail<T>(
    kind: ErrorKind,
    message: impl Into<String>,
) -> Result<T> {
    Err(app(kind, message))
}

pub fn bail_config<T>(message: impl Into<String>) -> Result<T> {
    bail(ErrorKind::Config, message)
}

pub fn bail_usage<T>(message: impl Into<String>) -> Result<T> {
    bail(ErrorKind::Usage, message)
}

pub fn bail_storage<T>(message: impl Into<String>) -> Result<T> {
    bail(ErrorKind::Storage, message)
}

pub fn bail_not_found<T>(message: impl Into<String>) -> Result<T> {
    bail(ErrorKind::NotFound, message)
}

pub fn bail_network<T>(message: impl Into<String>) -> Result<T> {
    bail(ErrorKind::Network, message)
}

pub fn bail_validation<T>(message: impl Into<String>) -> Result<T> {
    bail(ErrorKind::Validation, message)
}

pub fn bail_privacy<T>(message: impl Into<String>) -> Result<T> {
    bail(ErrorKind::Privacy, message)
}

/// Walk the `anyhow` context chain and return the most specific known kind.
pub fn classify(error: &Error) -> ErrorKind {
    for cause in error.chain() {
        if let Some(app) = cause.downcast_ref::<AppError>() {
            return app.kind();
        }
    }

    let mut storage = false;
    let mut network = false;
    let mut validation = false;
    let mut not_found = false;
    for cause in error.chain() {
        if cause
            .downcast_ref::<rusqlite::Error>()
            .is_some()
        {
            storage = true;
        }
        if cause
            .downcast_ref::<reqwest::Error>()
            .is_some()
        {
            network = true;
        }
        if cause
            .downcast_ref::<serde_json::Error>()
            .is_some()
        {
            validation = true;
        }
        if let Some(io_error) =
            cause.downcast_ref::<std::io::Error>()
            && io_error.kind() == std::io::ErrorKind::NotFound
        {
            not_found = true;
        }
    }
    if storage {
        ErrorKind::Storage
    } else if network {
        ErrorKind::Network
    } else if validation {
        ErrorKind::Validation
    } else if not_found {
        ErrorKind::NotFound
    } else {
        ErrorKind::Generic
    }
}

pub fn exit_code(error: &Error) -> i32 {
    classify(error).exit_code()
}

/// Print an error in text or JSON form. JSON mode also reports the kind and exit
/// code so scripts can branch without parsing prose.
pub fn report(
    error: &Error,
    json_output: bool,
) {
    let kind = classify(error);
    crate::logging::log(format!(
        "error[{}]: {error:#}",
        kind.as_str()
    ));
    if json_output {
        println!(
            "{}",
            serde_json::json!({
                "ok": false,
                "kind": kind.as_str(),
                "exitCode": kind.exit_code(),
                "error": format!("{error:#}"),
            })
        );
    } else {
        eprintln!("error[{}]: {error:#}", kind.as_str());
        eprintln!("hint: {}", kind.hint());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    #[test]
    fn reserved_exit_codes_are_stable() {
        assert_eq!(ErrorKind::Generic.exit_code(), 1);
        assert_eq!(ErrorKind::Usage.exit_code(), 2);
        assert_eq!(ErrorKind::Config.exit_code(), 3);
        assert_eq!(ErrorKind::Storage.exit_code(), 4);
        assert_eq!(ErrorKind::NotFound.exit_code(), 5);
        assert_eq!(ErrorKind::Network.exit_code(), 6);
        assert_eq!(ErrorKind::Validation.exit_code(), 7);
        assert_eq!(ErrorKind::Privacy.exit_code(), 8);
    }

    #[test]
    fn kind_names_are_stable() {
        assert_eq!(ErrorKind::Generic.as_str(), "generic");
        assert_eq!(ErrorKind::Config.as_str(), "config");
        assert_eq!(ErrorKind::NotFound.as_str(), "not-found");
        assert_eq!(ErrorKind::Privacy.as_str(), "privacy");
    }

    #[test]
    fn every_kind_has_a_hint() {
        for kind in [
            ErrorKind::Generic,
            ErrorKind::Usage,
            ErrorKind::Config,
            ErrorKind::Storage,
            ErrorKind::NotFound,
            ErrorKind::Network,
            ErrorKind::Validation,
            ErrorKind::Privacy,
        ] {
            assert!(!kind.hint().is_empty());
        }
    }

    #[test]
    fn app_errors_classify_by_kind() {
        for kind in [
            ErrorKind::Config,
            ErrorKind::Storage,
            ErrorKind::NotFound,
            ErrorKind::Network,
            ErrorKind::Validation,
            ErrorKind::Privacy,
        ] {
            let error = app(kind, "boom");
            assert_eq!(classify(&error), kind);
        }
    }

    #[test]
    fn context_preserves_the_root_cause() {
        let error = Err::<(), _>(app(ErrorKind::Config, "inner"))
            .context("outer")
            .unwrap_err();
        assert_eq!(classify(&error), ErrorKind::Config);
    }

    #[test]
    fn serde_errors_classify_as_validation() {
        let error: Error =
            serde_json::from_str::<serde_json::Value>("{")
                .unwrap_err()
                .into();
        assert_eq!(classify(&error), ErrorKind::Validation);
    }

    #[test]
    fn unknown_errors_stay_generic() {
        let error = anyhow::anyhow!("plain failure");
        assert_eq!(classify(&error), ErrorKind::Generic);
        assert_eq!(exit_code(&error), 1);
    }

    #[test]
    fn io_not_found_is_not_found() {
        let error: Error = std::fs::read_to_string(
            "definitely-missing-opencode-mem-file",
        )
        .unwrap_err()
        .into();
        assert_eq!(classify(&error), ErrorKind::NotFound);
    }
}
