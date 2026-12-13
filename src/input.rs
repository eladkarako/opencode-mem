//! Input parsing and validation.
//!
//! Keeping these pure helpers out of `runtime` makes the CLI validation rules
//! unit-testable without spawning a process or touching the filesystem.

use anyhow::{Context, Result};
use serde_json::{Map, Value};
use std::io::Read;

/// Read all of stdin as UTF-8 (lossy if the caller piped invalid bytes).
///
/// `add`, `import` (with `--input -`) and capture use this when the argument is
/// omitted or `-`. Doctests pass `no_run` because a real terminal would wait
/// for end-of-file.
///
/// # Examples
///
/// ```no_run
/// # fn main() -> anyhow::Result<()> {
/// let text = opencode_mem::input::read_stdin()?;
/// println!("{} bytes from stdin", text.len());
/// # Ok(())
/// # }
/// ```
pub fn read_stdin() -> Result<String> {
    let mut buffer = String::new();
    std::io::stdin()
        .read_to_string(&mut buffer)
        .context("read stdin")?;
    Ok(buffer)
}

/// Parse an optional `--metadata` JSON object.
///
/// Missing input means "no metadata". Arrays, scalars and malformed JSON are
/// rejected with [`crate::error::ErrorKind::Validation`] (exit code 7), because
/// silently storing a non-object would produce metadata the TypeScript reader
/// cannot merge.
///
/// # Examples
///
/// ```
/// use opencode_mem::input::parse_metadata;
///
/// let metadata = parse_metadata(Some(r#"{"source":"cli","n":1}"#)).unwrap();
/// assert_eq!(metadata["source"], "cli");
///
/// assert!(parse_metadata(None).unwrap().is_empty());
/// assert!(parse_metadata(Some("[1, 2]")).is_err());
/// assert!(parse_metadata(Some("{not json")).is_err());
/// ```
pub fn parse_metadata(
    raw: Option<&str>
) -> Result<Map<String, Value>> {
    let Some(raw) = raw else {
        return Ok(Map::new());
    };
    let value: Value =
        serde_json::from_str(raw).map_err(|error| {
            crate::error::app(
                crate::error::ErrorKind::Validation,
                format!("metadata must be valid JSON: {error}"),
            )
        })?;
    value
        .as_object()
        .cloned()
        .ok_or_else(|| {
            crate::error::app(
                crate::error::ErrorKind::Validation,
                "metadata must be a JSON object",
            )
        })
}

/// Similarity thresholds must be a finite value in `[0, 1]`.
///
/// `NaN` and infinities are rejected even though they compare oddly, so a
/// configuration typo cannot make every search return zero results.
///
/// # Examples
///
/// ```
/// use opencode_mem::input::validate_threshold;
///
/// assert_eq!(validate_threshold(0.0, "threshold").unwrap(), 0.0);
/// assert_eq!(validate_threshold(1.0, "threshold").unwrap(), 1.0);
/// assert!(validate_threshold(f32::NAN, "threshold").is_err());
/// assert!(validate_threshold(1.5, "threshold").is_err());
/// ```
pub fn validate_threshold(
    value: f32,
    label: &str,
) -> Result<f32> {
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        return crate::error::bail_validation(format!(
            "{label} must be between 0 and 1, got {value}"
        ));
    }
    Ok(value)
}

/// Limits must be positive and bounded so a typo cannot scan forever.
///
/// # Examples
///
/// ```
/// use opencode_mem::input::validate_limit;
///
/// assert_eq!(validate_limit(10, "limit", 10_000).unwrap(), 10);
/// assert!(validate_limit(0, "limit", 10_000).is_err());
/// assert!(validate_limit(10_001, "limit", 10_000).is_err());
/// ```
pub fn validate_limit(
    value: usize,
    label: &str,
    max: usize,
) -> Result<usize> {
    if value == 0 {
        return crate::error::bail_validation(format!(
            "{label} must be at least 1"
        ));
    }
    if value > max {
        return crate::error::bail_validation(format!(
            "{label} must be at most {max}, got {value}"
        ));
    }
    Ok(value)
}

/// Day counts are unbounded in practice but must fit a sane range.
///
/// 100 years is the ceiling: it accepts "effectively forever" retention values
/// while still catching a mistyped timestamp such as `1750000000`.
///
/// # Examples
///
/// ```
/// use opencode_mem::input::validate_days;
///
/// assert_eq!(validate_days(0, "retention").unwrap(), 0);
/// assert_eq!(validate_days(36_500, "retention").unwrap(), 36_500);
/// assert!(validate_days(36_501, "retention").is_err());
/// ```
pub fn validate_days(
    value: u64,
    label: &str,
) -> Result<u64> {
    const MAX_DAYS: u64 = 36_500;
    if value > MAX_DAYS {
        return crate::error::bail_validation(format!(
            "{label} must be at most {MAX_DAYS} days, got {value}"
        ));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_defaults_to_an_empty_object() {
        assert!(parse_metadata(None).unwrap().is_empty());
    }

    #[test]
    fn metadata_parses_an_object() {
        let map = parse_metadata(Some(r#"{"source":"cli","n":1}"#))
            .unwrap();
        assert_eq!(
            map.get("source")
                .and_then(|v| v.as_str()),
            Some("cli")
        );
        assert_eq!(map.get("n").and_then(|v| v.as_i64()), Some(1));
    }

    #[test]
    fn metadata_rejects_arrays_and_invalid_json() {
        assert!(parse_metadata(Some("[1,2]")).is_err());
        assert!(parse_metadata(Some("{not json")).is_err());
    }

    #[test]
    fn thresholds_must_be_within_the_unit_interval() {
        assert_eq!(
            validate_threshold(0.5, "threshold").unwrap(),
            0.5
        );
        assert_eq!(
            validate_threshold(0.0, "threshold").unwrap(),
            0.0
        );
        assert_eq!(
            validate_threshold(1.0, "threshold").unwrap(),
            1.0
        );
        assert!(validate_threshold(-0.1, "threshold").is_err());
        assert!(validate_threshold(1.1, "threshold").is_err());
    }

    #[test]
    fn non_finite_thresholds_are_rejected() {
        assert!(validate_threshold(f32::NAN, "threshold").is_err());
        assert!(
            validate_threshold(f32::INFINITY, "threshold").is_err()
        );
    }

    #[test]
    fn limits_must_be_positive_and_bounded() {
        assert_eq!(validate_limit(1, "limit", 100).unwrap(), 1);
        assert_eq!(validate_limit(100, "limit", 100).unwrap(), 100);
        assert!(validate_limit(0, "limit", 100).is_err());
        assert!(validate_limit(101, "limit", 100).is_err());
    }

    #[test]
    fn day_counts_are_bounded() {
        assert_eq!(validate_days(0, "days").unwrap(), 0);
        assert_eq!(validate_days(36_500, "days").unwrap(), 36_500);
        assert!(validate_days(36_501, "days").is_err());
    }
}
