//! Optional file logging controlled by `OPENCODE_MEM_LOG_FILE`.
//!
//! The console build only logs when the variable is set. Each line is timestamped
//! and appended, so long-running commands (`watch`) leave an audit trail without
//! spamming stderr.
//!
//! # Design choices
//!
//! * The path is resolved **once** at startup into a `OnceLock`; changing the
//!   environment later has no effect and is not observed by `log()`.
//! * Logging never fails the command. A missing directory, a read-only file or a
//!   full disk is ignored: diagnostics must not mask the real result.
//! * Tilde and relative paths are resolved with the normal path rules, so
//!   `OPENCODE_MEM_LOG_FILE=~/ocmem.log` works on every platform.
//! * `log()` is safe to call from any thread (each write opens the file in
//!   append mode, so lines from the worker and main thread do not interleave
//!   inside a write on normal filesystems).

use crate::paths::env;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static LOG_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Resolve the log destination from the process environment.
pub fn init() {
    let _ =
        LOG_PATH.set(log_path_from(|name| std::env::var(name).ok()));
}

/// Testable resolver: empty or missing values disable logging.
pub fn log_path_from<F>(lookup: F) -> Option<PathBuf>
where
    F: Fn(&str) -> Option<String>,
{
    let raw = lookup(env::LOG_FILE)?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let home = dirs::home_dir()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    crate::paths::resolve_path_with(
        trimmed,
        &home,
        &crate::paths::cwd(),
    )
    .ok()
}

/// Append a timestamped line to the configured log file, if any.
pub fn log(message: impl AsRef<str>) {
    let path = LOG_PATH.get().cloned().flatten();
    write_line(path.as_deref(), message.as_ref());
}

fn write_line(
    path: Option<&Path>,
    message: &str,
) {
    let Some(path) = path else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(
            file,
            "{} {message}",
            chrono::Utc::now().to_rfc3339()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_log_file_disables_logging() {
        assert!(log_path_from(|_| None).is_none());
    }

    #[test]
    fn blank_log_file_disables_logging() {
        assert!(log_path_from(|_| Some("   ".into())).is_none());
    }

    #[test]
    fn tilde_is_expanded_against_home() {
        let path =
            log_path_from(|_| Some("~/ocmem.log".into())).unwrap();
        assert!(path.ends_with("ocmem.log"));
        assert!(!path.to_string_lossy().starts_with('~'));
    }

    #[test]
    fn relative_log_file_is_absolute() {
        let path = log_path_from(|_| Some("logs/ocmem.log".into()))
            .unwrap();
        assert!(path.is_absolute());
        assert!(
            path.ends_with("logs/ocmem.log")
                || path.ends_with("logs\\ocmem.log")
        );
    }

    #[test]
    fn write_line_appends_only_when_configured() {
        let path = std::env::temp_dir().join(format!(
            "opencode-mem-log-{}-{}.log",
            std::process::id(),
            crate::store::now_ms()
        ));
        write_line(Some(&path), "first");
        write_line(Some(&path), "second");
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains("first"));
        assert!(text.contains("second"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn write_line_is_a_noop_without_a_path() {
        // Must not panic.
        write_line(None, "ignored");
    }
}
