//! Best-effort credential / `<private>` redaction before text is stored or sent.

use fancy_regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

const REDACTED: &str = "[REDACTED]";
static PRIVATE_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)<(/?)\s*private\s*>")
        .expect("private tag regex")
});

static CREDENTIAL_PATTERNS: LazyLock<Vec<(Regex, &'static str)>> =
    LazyLock::new(|| {
        [
        (
            r"(?<![\w-])ghs_[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}(?![\w-])",
            "github-token",
        ),
        (
            r"(?<![\w-])gh[pousr]_[A-Za-z0-9_]{36,}(?![\w-])",
            "github-token",
        ),
        (
            r"(?<![\w-])github_pat_[A-Za-z0-9_]{40,}(?![\w-])",
            "github-token",
        ),
        (
            r"(?<![\w-])sk-(?:proj-|svcacct-|ant-api\d+-)[A-Za-z0-9_-]{20,}(?![\w-])",
            "api-key",
        ),
        (r"(?<![\w-])sk-or-v1-[a-fA-F0-9]{64}(?![\w-])", "api-key"),
        (r"(?<![\w-])sk-[A-Za-z0-9]{48}(?![\w-])", "api-key"),
        (r"(?<![\w-])AIza[A-Za-z0-9_-]{35}(?![\w-])", "api-key"),
        (
            r"(?<![\w-])xox[baprs]-[0-9]{6,}-[A-Za-z0-9-]{10,}(?![\w-])",
            "slack-token",
        ),
        (
            r"(?<![\w])(?:AKIA|ASIA)[A-Z0-9]{16}(?![\w])",
            "aws-access-key",
        ),
    ]
    .into_iter()
    .map(|(pattern, kind)| (Regex::new(pattern).expect("credential regex"), kind))
    .collect()
    });

const CREDENTIAL_KEY_NAME: &str = r"(?:[\w]+[_-])?(?:api[_-]?key|access[_-]?token|auth[_-]?token|client[_-]?secret|secret[_-]?key|password|passwd)";
static BEARER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(Bearer[ \t]+)([A-Za-z0-9._~+/-]{12,}=*)(?![\w.~+/-])")
        .expect("bearer regex")
});
static CREDENTIAL_ASSIGNMENT: LazyLock<Regex> = LazyLock::new(
    || {
        Regex::new(&format!(
        r#"(?i)\b({CREDENTIAL_KEY_NAME}\b["']?\s*[:=]\s*)(["']?)([A-Za-z0-9_+/=-]{{8,}})\2(?![\w.+/-])"#
    ))
    .expect("assignment regex")
    },
);
static CREDENTIAL_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"(?i)^{CREDENTIAL_KEY_NAME}$"))
        .expect("key regex")
});
static PEM_OPENER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"-----BEGIN ((?:[A-Z0-9]+ )?PRIVATE KEY)(?:-----)?")
        .expect("pem regex")
});

/// Remove `<private>...</private>` regions and replace them with `[REDACTED]`.
///
/// The parser is intentionally fail-closed:
///
/// * nested tags are tracked with a depth counter, so inner content never
///   leaks between an inner and outer closing tag;
/// * an unterminated `<private>` redacts everything to the end of the text;
/// * a stray `</private>` with no opener is dropped while the text around it
///   is kept (there is no secret to hide, but the tag itself is noise);
/// * matching is case-insensitive and tolerates whitespace after `<`.
///
/// This runs before every credential regex, so a secret inside a private block
/// is removed even if it would not match any credential pattern.
///
/// # Examples
///
/// ```
/// use opencode_mem::privacy::strip_private_content;
///
/// assert_eq!(
///     strip_private_content("before <private>secret</private> after"),
///     "before [REDACTED] after"
/// );
/// assert_eq!(
///     strip_private_content("a <PRIVATE>x<private>y</private>z</PRIVATE> b"),
///     "a [REDACTED] b"
/// );
/// // Unclosed blocks swallow the rest of the text.
/// assert_eq!(strip_private_content("before <private>secret"), "before [REDACTED]");
/// ```
pub fn strip_private_content(content: &str) -> String {
    if !content.contains('<') {
        return content.to_string();
    }
    let mut result = String::with_capacity(content.len());
    let mut depth = 0usize;
    let mut cursor = 0usize;
    for found in PRIVATE_TAG.find_iter(content) {
        let Ok(found) = found else { continue };
        let tag = found.as_str();
        let closing = tag
            .strip_prefix("</")
            .or_else(|| tag.strip_prefix("< /"))
            .is_some()
            || tag.starts_with("</");
        if !closing {
            if depth == 0 {
                result.push_str(&content[cursor..found.start()]);
            }
            depth += 1;
        } else if depth == 0 {
            result.push_str(&content[cursor..found.start()]);
        } else {
            depth -= 1;
            if depth == 0 {
                result.push_str(REDACTED);
            }
        }
        cursor = found.end();
    }
    if depth > 0 {
        result.push_str(REDACTED);
        return result;
    }
    result.push_str(&content[cursor..]);
    result
}

/// Whether nothing but private/empty content remains after stripping.
///
/// The CLI rejects such memories with exit code 8 instead of storing a
/// meaningless `[REDACTED]` row. Whitespace-only content counts as fully
/// private for the same reason.
///
/// # Examples
///
/// ```
/// use opencode_mem::privacy::is_fully_private;
///
/// assert!(is_fully_private("<private>x</private>"));
/// assert!(is_fully_private("   "));
/// assert!(!is_fully_private("public <private>secret</private>"));
/// ```
pub fn is_fully_private(content: &str) -> bool {
    let stripped = strip_private_content(content);
    let trimmed = stripped.trim();
    trimmed == REDACTED || trimmed.is_empty()
}

fn redact_private_keys(content: &str) -> String {
    let mut result = String::with_capacity(content.len());
    let mut cursor = 0usize;
    for found in PEM_OPENER.find_iter(content) {
        let Ok(found) = found else { continue };
        let Some(caps) = PEM_OPENER
            .captures(found.as_str())
            .ok()
            .flatten()
        else {
            continue;
        };
        let label = caps
            .get(1)
            .map(|m| m.as_str())
            .unwrap_or("PRIVATE KEY");
        result.push_str(&content[cursor..found.start()]);
        result.push_str("[REDACTED:private-key]");
        let end_marker = format!("-----END {label}-----");
        match content[found.end()..].find(&end_marker) {
            Some(relative) => {
                cursor = found.end() + relative + end_marker.len();
            }
            None => return result,
        }
    }
    result.push_str(&content[cursor..]);
    result
}

fn is_placeholder(value: &str) -> bool {
    value.starts_with("YOUR_")
        || value.starts_with("REPLACE_")
        || value.starts_with("EXAMPLE_")
        || value == "TOKEN_PLACEHOLDER"
}

fn has_credential_evidence(value: &str) -> bool {
    !is_placeholder(value)
        && value
            .chars()
            .any(|c| c.is_ascii_alphabetic())
        && value
            .chars()
            .filter(|c| c.is_ascii_digit())
            .count()
            >= 4
}

fn is_credential_literal(value: &str) -> bool {
    value.len() >= 8
        && value.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '_' | '+' | '/' | '=' | '-')
        })
        && has_credential_evidence(value)
}

/// Sanitize text before it is stored, embedded or sent to an LLM.
///
/// The order matters:
///
/// 1. strip `<private>` regions (fail-closed);
/// 2. redact whole PEM private-key blocks, including the body;
/// 3. redact known token shapes (GitHub/OpenAI/AWS/Slack/Google);
/// 4. redact `Bearer` tokens that look like credentials;
/// 5. redact `password=...` / `API_KEY: ...` assignments.
///
/// Steps 4 and 5 use a small "credential evidence" heuristic (at least one
/// letter and four digits, and not a `YOUR_...` placeholder) so documentation
/// such as `password: example` is left readable. This is best-effort, not a
/// guarantee; use `<private>` for anything that must never be stored.
///
/// # Examples
///
/// ```
/// use opencode_mem::privacy::sanitize_memory_content;
///
/// let text = sanitize_memory_content(
///     "key sk-012345678901234567890123456789012345678901234567 and password=\"hunter2hunter3hunter4hunter5\"",
/// );
/// assert!(text.contains("[REDACTED:api-key]"));
/// assert!(!text.contains("hunter2hunter3hunter4hunter5"));
///
/// // Placeholders survive so config examples stay usable.
/// let doc = sanitize_memory_content("API_KEY=YOUR_API_KEY_HERE");
/// assert_eq!(doc, "API_KEY=YOUR_API_KEY_HERE");
/// ```
pub fn sanitize_memory_content(content: &str) -> String {
    let mut result =
        redact_private_keys(&strip_private_content(content));
    for (pattern, kind) in CREDENTIAL_PATTERNS.iter() {
        result = pattern
            .replace_all(&result, format!("[REDACTED:{kind}]"))
            .into_owned();
    }
    result = BEARER
        .replace_all(
            &result,
            |caps: &fancy_regex::Captures<'_, str>| {
                let value = caps
                    .get(2)
                    .map(|m| m.as_str())
                    .unwrap_or("");
                if has_credential_evidence(value) {
                    format!("{}[REDACTED:bearer-token]", &caps[1])
                } else {
                    caps.get(0)
                        .map(|m| m.as_str().to_string())
                        .unwrap_or_default()
                }
            },
        )
        .into_owned();
    result = CREDENTIAL_ASSIGNMENT
        .replace_all(
            &result,
            |caps: &fancy_regex::Captures<'_, str>| {
                let quote = caps
                    .get(2)
                    .map(|m| m.as_str())
                    .unwrap_or("");
                let value = caps
                    .get(3)
                    .map(|m| m.as_str())
                    .unwrap_or("");
                let prefix = caps
                    .get(1)
                    .map(|m| m.as_str())
                    .unwrap_or("");
                let env_like = prefix
                    .trim_end_matches(['=', ':', ' ', '"', '\''])
                    .chars()
                    .all(|c| {
                        c.is_ascii_uppercase()
                            || c.is_ascii_digit()
                            || c == '_'
                    });
                if (!quote.is_empty() || env_like)
                    && is_credential_literal(value)
                {
                    format!(
                        "{prefix}{quote}[REDACTED:credential]{quote}"
                    )
                } else {
                    caps.get(0)
                        .map(|m| m.as_str().to_string())
                        .unwrap_or_default()
                }
            },
        )
        .into_owned();
    result
}

/// Recursively sanitize every string in a JSON value.
///
/// Object keys are not modified, but a key that looks like a credential name
/// (`apiKey`, `client_secret`, `password`, ...) causes its string value to be
/// replaced wholesale when the value looks like a real secret. This catches
/// profiles and LLM payloads where the secret is a bare token with no shape the
/// text regexes recognize.
///
/// # Examples
///
/// ```
/// use serde_json::json;
/// use opencode_mem::privacy::sanitize_json_value;
///
/// let value = json!({
///     "note": "public",
///     "apiKey": "abcd1234efgh5678",
///     "nested": ["sk-012345678901234567890123456789012345678901234567"]
/// });
/// let clean = sanitize_json_value(&value);
/// assert_eq!(clean["note"], "public");
/// assert_eq!(clean["apiKey"], "[REDACTED:credential]");
/// assert_eq!(clean["nested"][0], "[REDACTED:api-key]");
/// ```
pub fn sanitize_json_value(value: &Value) -> Value {
    match value {
        Value::String(text) => {
            Value::String(sanitize_memory_content(text))
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(sanitize_json_value)
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| {
                    let sanitized = match value {
                        Value::String(text)
                            if CREDENTIAL_KEY
                                .is_match(key)
                                .unwrap_or(false)
                                && is_credential_literal(text) =>
                        {
                            Value::String(
                                "[REDACTED:credential]".into(),
                            )
                        }
                        other => sanitize_json_value(other),
                    };
                    (key.clone(), sanitized)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Truncate to at most `max` bytes on a UTF-8 boundary.
///
/// Unlike [`crate::store::truncate_utf8`] this adds no marker: it is used for
/// LLM context budgets where every byte counts. The result may be shorter than
/// `max` when the cut would split a multi-byte character.
///
/// # Examples
///
/// ```
/// use opencode_mem::privacy::truncate_bytes;
///
/// assert_eq!(truncate_bytes("hello", 10), "hello");
/// assert_eq!(truncate_bytes("café", 4), "caf");
/// ```
pub fn truncate_bytes(
    text: &str,
    max: usize,
) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn private_tags_are_replaced() {
        assert_eq!(
            strip_private_content(
                "before <private>secret</private> after"
            ),
            "before [REDACTED] after"
        );
    }

    #[test]
    fn unclosed_private_tags_redact_the_tail() {
        assert_eq!(
            strip_private_content("before <private>secret"),
            "before [REDACTED]"
        );
    }

    #[test]
    fn fully_private_detection_covers_empty_and_redacted() {
        assert!(is_fully_private("<private>x</private>"));
        assert!(is_fully_private("   "));
        assert!(!is_fully_private("hello"));
    }

    #[test]
    fn bearer_tokens_are_redacted() {
        let output = sanitize_memory_content(
            "Authorization: Bearer abcdef1234567890",
        );
        assert!(output.contains("[REDACTED:bearer-token]"));
        assert!(!output.contains("abcdef1234567890"));
    }

    #[test]
    fn api_keys_are_redacted() {
        let key = format!("sk-{}", "a".repeat(48));
        let output = sanitize_memory_content(&format!("key {key}"));
        assert!(output.contains("[REDACTED:api-key]"));
        assert!(!output.contains(&key));
    }

    #[test]
    fn credential_assignments_are_redacted() {
        let output =
            sanitize_memory_content(r#"api_key = "abcdef123456""#);
        assert!(output.contains("[REDACTED:credential]"));
        assert!(!output.contains("abcdef123456"));
    }

    #[test]
    fn bare_lowercase_assignments_are_left_alone() {
        // Matches the original TypeScript behavior: unquoted lowercase values
        // could be code references, so only quoted literals or UPPER_CASE
        // environment assignments are treated as credentials.
        let text = "api_key = abcdef123456";
        assert_eq!(sanitize_memory_content(text), text);
    }

    #[test]
    fn private_keys_are_redacted() {
        let text = "-----BEGIN RSA PRIVATE KEY-----\nMIIEsecret\n-----END RSA PRIVATE KEY-----";
        let output = sanitize_memory_content(text);
        assert!(output.contains("[REDACTED:private-key]"));
        assert!(!output.contains("MIIEsecret"));
    }

    #[test]
    fn placeholders_are_preserved() {
        assert_eq!(
            sanitize_memory_content("YOUR_TOKEN_HERE"),
            "YOUR_TOKEN_HERE"
        );
    }

    #[test]
    fn json_credentials_are_redacted_by_key() {
        let value = sanitize_json_value(&json!({
            "apiKey": "abcdef123456",
            "note": "hello",
        }));
        assert_eq!(value["apiKey"], "[REDACTED:credential]");
        assert_eq!(value["note"], "hello");
    }

    #[test]
    fn truncate_bytes_keeps_char_boundaries() {
        let text = "héllo";
        let truncated = truncate_bytes(text, 2);
        assert!(truncated.is_char_boundary(truncated.len()));
        assert!(text.starts_with(&truncated));
        assert_eq!(truncate_bytes("abc", 10), "abc");
    }
}
