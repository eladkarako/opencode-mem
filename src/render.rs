//! Output rendering helpers shared by the CLI runtime.
//!
//! These are pure functions so JSON shapes and truncation behavior can be
//! verified without opening a store.

use crate::store::MemoryRecord;
use serde_json::{Value, json};

/// Collapse whitespace and clip to `max_chars`, appending an ellipsis.
///
/// Counting is in `char`s, not bytes, so CJK and emoji do not get split. A
/// `max_chars` of zero still produces a single ellipsis rather than panicking
/// on `take(0)`.
///
/// # Examples
///
/// ```
/// use opencode_mem::render::one_line;
///
/// assert_eq!(one_line("  hello   world ", 100), "hello world");
/// assert_eq!(one_line("abcdefghij", 5), "abcd…");
/// assert_eq!(one_line("日本語テキスト", 3), "日本…");
/// ```
pub fn one_line(
    text: &str,
    max_chars: usize,
) -> String {
    let joined = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if joined.chars().count() > max_chars {
        let mut clipped: String = joined
            .chars()
            .take(max_chars.saturating_sub(1))
            .collect();
        clipped.push('…');
        clipped
    } else {
        joined
    }
}

/// Render an epoch-millisecond timestamp as RFC 3339.
///
/// An out-of-range timestamp falls back to "now" rather than failing; the value
/// came from a database and is only ever displayed.
///
/// # Examples
///
/// ```
/// use opencode_mem::render::format_ms;
///
/// assert_eq!(format_ms(0), "1970-01-01T00:00:00+00:00");
/// ```
pub fn format_ms(value: i64) -> String {
    chrono::DateTime::from_timestamp_millis(value)
        .unwrap_or_else(chrono::Utc::now)
        .to_rfc3339()
}

/// Convert a stored memory row into the JSON shape used by `--json`.
pub fn memory_value(row: &MemoryRecord) -> Value {
    let tags: Vec<String> = row
        .tags
        .as_deref()
        .map(|text| {
            text.split(',')
                .map(|tag| tag.trim().to_string())
                .filter(|tag| !tag.is_empty())
                .collect()
        })
        .unwrap_or_default();
    json!({
        "id": row.id.clone(),
        "content": row.content.clone(),
        "containerTag": row.container_tag.clone(),
        "tags": tags,
        "type": row.memory_type.clone(),
        "createdAt": row.created_at,
        "updatedAt": row.updated_at,
        "metadata": row.metadata.as_deref().and_then(|text| serde_json::from_str::<Value>(text).ok()),
        "isPinned": row.is_pinned,
        "sessionId": row.session_id.clone(),
        "deletedAt": row.deleted_at,
        "displayName": row.display_name.clone(),
        "userName": row.user_name.clone(),
        "userEmail": row.user_email.clone(),
        "projectPath": row.project_path.clone(),
        "projectName": row.project_name.clone(),
        "gitRepoUrl": row.git_repo_url.clone(),
        "dimensions": row.vector.len(),
    })
}

/// Blank out secret config values before printing `config show --json`.
///
/// An empty secret becomes `null` (it is not a secret), and a non-empty one
/// becomes `[REDACTED]`. The key is still present so a consumer can tell
/// "configured but hidden" from "not present".
///
/// # Examples
///
/// ```
/// use serde_json::json;
/// use opencode_mem::render::redact_secrets;
///
/// let mut value = json!({"embeddingApiKey": "sk-secret", "memoryApiKey": ""});
/// redact_secrets(&mut value);
/// assert_eq!(value["embeddingApiKey"], "[REDACTED]");
/// assert_eq!(value["memoryApiKey"], serde_json::Value::Null);
/// ```
pub fn redact_secrets(config: &mut Value) {
    for key in ["embeddingApiKey", "memoryApiKey"] {
        if let Some(value) = config.get_mut(key) {
            if value
                .as_str()
                .map(|text| !text.is_empty())
                .unwrap_or(false)
            {
                *value = json!("[REDACTED]");
            } else {
                *value = Value::Null;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> MemoryRecord {
        MemoryRecord {
            id: "mem_1".into(),
            content: "hello world".into(),
            vector: vec![0.1, 0.2, 0.3],
            tags_vector: None,
            container_tag: "opencode_project_0123456789abcdef"
                .into(),
            tags: Some("a, b,,c".into()),
            memory_type: Some("note".into()),
            created_at: 1_700_000_000_000,
            updated_at: 1_700_000_100_000,
            metadata: Some(r#"{"source":"cli"}"#.into()),
            is_pinned: true,
            session_id: Some("ses_1".into()),
            deleted_at: None,
            display_name: Some("demo".into()),
            user_name: None,
            user_email: None,
            project_path: Some("D:/demo".into()),
            project_name: Some("demo".into()),
            git_repo_url: None,
        }
    }

    #[test]
    fn short_text_is_collapsed_but_unchanged() {
        assert_eq!(one_line("  hello   world ", 100), "hello world");
    }

    #[test]
    fn long_text_is_clipped_with_an_ellipsis() {
        let clipped = one_line("abcdefghij", 5);
        assert_eq!(clipped.chars().count(), 5);
        assert!(clipped.ends_with('…'));
        assert!(clipped.starts_with("abcd"));
    }

    #[test]
    fn timestamps_render_as_rfc3339() {
        assert_eq!(format_ms(0), "1970-01-01T00:00:00+00:00");
    }

    #[test]
    fn memory_value_exposes_split_tags_and_dimensions() {
        let value = memory_value(&record());
        assert_eq!(value["id"], "mem_1");
        assert_eq!(value["tags"], json!(["a", "b", "c"]));
        assert_eq!(value["dimensions"], 3);
        assert_eq!(value["metadata"]["source"], "cli");
        assert_eq!(value["isPinned"], true);
        assert_eq!(value["deletedAt"], Value::Null);
    }

    #[test]
    fn redaction_clears_empty_secrets_and_masks_real_ones() {
        let mut value = json!({"embeddingApiKey": "sk-secret", "memoryApiKey": ""});
        redact_secrets(&mut value);
        assert_eq!(value["embeddingApiKey"], "[REDACTED]");
        assert_eq!(value["memoryApiKey"], Value::Null);
    }

    #[test]
    fn redaction_ignores_missing_keys() {
        let mut value = json!({"other": 1});
        redact_secrets(&mut value);
        assert_eq!(value["other"], 1);
    }
}
