//! Vector encoding and the lexical half of hybrid search.
//!
//! # The on-disk "format"
//!
//! There is no header and no version byte. A vector is the raw concatenation of
//! IEEE-754 `f32` values in **little-endian** order, four bytes each. This is
//! exactly what the TypeScript build (via Turso) wrote, so existing shards stay
//! readable. Consequences worth knowing:
//!
//! * The length of the BLOB divided by four is the dimension. A database
//!   produced by a different model therefore looks like a shorter/longer vector,
//!   which is why [`crate::config::Config::embedding_fingerprint`] is stored in
//!   `shard_metadata` and checked before searching.
//! * A malformed BLOB (length not divisible by four) decodes to an empty
//!   vector instead of panicking; the row is then skipped by similarity.
//! * Endianness is fixed, not native. A shard copied from a big-endian machine
//!   would still decode correctly.
//!
//! The keyword helpers below are deliberately cheap: they run on every row
//! during a shard scan and only need to break ties between semantically close
//! results.

use std::collections::HashSet;

/// Encode a vector as the raw little-endian `f32` BLOB stored in shards.
///
/// # Examples
///
/// ```
/// use opencode_mem::store::vec_to_blob;
///
/// let blob = vec_to_blob(&[1.0, -0.5]);
/// assert_eq!(blob.len(), 8);
/// assert_eq!(&blob[..4], &1.0f32.to_le_bytes());
/// ```
pub fn vec_to_blob(vector: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vector.len() * 4);
    for value in vector {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// Decode a raw little-endian `f32` BLOB.
///
/// Returns an empty vector for truncated/corrupt BLOBs rather than failing the
/// whole search: one bad row must not make the store unusable.
///
/// # Examples
///
/// ```
/// use opencode_mem::store::{blob_to_vec, vec_to_blob};
///
/// let vector = vec![0.25, -1.5, 3.0];
/// assert_eq!(blob_to_vec(&vec_to_blob(&vector)), vector);
/// assert!(blob_to_vec(&[1, 2, 3]).is_empty());
/// ```
pub fn blob_to_vec(blob: &[u8]) -> Vec<f32> {
    if !blob.len().is_multiple_of(4) {
        return Vec::new();
    }
    blob.as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| {
            f32::from_le_bytes([
                chunk[0], chunk[1], chunk[2], chunk[3],
            ])
        })
        .collect()
}

/// Cosine similarity, clamped to `0..=1`.
///
/// The original compares `1 - cosine_distance` and treats the result as a
/// confidence score, so negative cosine values are clamped to zero here as
/// well. Vectors of different lengths are compared over their common prefix;
/// that only happens when a shard was written with a different model and the
/// fingerprint check was bypassed.
///
/// # Examples
///
/// ```
/// use opencode_mem::store::cosine_similarity;
///
/// assert!((cosine_similarity(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
/// assert!(cosine_similarity(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-6);
/// // Opposite vectors clamp to zero, never a negative score.
/// assert_eq!(cosine_similarity(&[1.0, 0.0], &[-1.0, 0.0]), 0.0);
/// ```
pub fn cosine_similarity(
    left: &[f32],
    right: &[f32],
) -> f32 {
    let count = left.len().min(right.len());
    if count == 0 {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut left_norm = 0.0f32;
    let mut right_norm = 0.0f32;
    for index in 0..count {
        let a = left[index];
        let b = right[index];
        dot += a * b;
        left_norm += a * a;
        right_norm += b * b;
    }
    if left_norm == 0.0 || right_norm == 0.0 {
        return 0.0;
    }
    (dot / (left_norm.sqrt() * right_norm.sqrt())).clamp(0.0, 1.0)
}

/// Render tags as the text embedded alongside a memory's content.
///
/// The `Topics: ` prefix is part of the original prompt format; changing it
/// changes stored `tags_vector` values and should be accompanied by
/// `opencode-mem migrate --reembed`.
///
/// # Examples
///
/// ```
/// use opencode_mem::store::format_tags_for_embedding;
///
/// let tags = vec!["rust".to_string(), "sqlite".to_string()];
/// assert_eq!(format_tags_for_embedding(&tags), "Topics: rust, sqlite");
/// ```
pub fn format_tags_for_embedding(tags: &[String]) -> String {
    format!("Topics: {}", tags.join(", "))
}

fn is_cjk(character: char) -> bool {
    matches!(character as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F)
}

/// Lowercase tokens used for the hybrid keyword score.
///
/// Quirks kept for compatibility with the original scoring:
///
/// * single-character Latin tokens are dropped (too noisy), but single CJK
///   characters are kept because one character is often a whole word;
/// * CJK characters are split into individual tokens instead of relying on
///   whitespace, which CJK text does not use;
/// * underscores are word characters (`max_open_connections` stays one token);
/// * duplicates are removed and at most 16 tokens are scored.
///
/// # Examples
///
/// ```
/// use opencode_mem::store::tokenize_query_text;
///
/// assert_eq!(
///     tokenize_query_text("Connection pool, pool!"),
///     vec!["connection".to_string(), "pool".to_string()]
/// );
/// assert!(tokenize_query_text("a b c").is_empty());
/// ```
pub fn tokenize_query_text(text: &str) -> Vec<String> {
    let mut normalized = String::with_capacity(text.len());
    for character in text
        .chars()
        .flat_map(char::to_lowercase)
    {
        if is_cjk(character) {
            normalized.push(' ');
            normalized.push(character);
            normalized.push(' ');
        } else if character.is_alphanumeric() || character == '_' {
            normalized.push(character);
        } else {
            normalized.push(' ');
        }
    }
    let mut seen = HashSet::new();
    normalized
        .split_whitespace()
        .filter(|token| {
            token.chars().count() > 1
                || token
                    .chars()
                    .next()
                    .map(is_cjk)
                    .unwrap_or(false)
        })
        .filter(|token| seen.insert((*token).to_string()))
        .take(16)
        .map(str::to_string)
        .collect()
}

/// Fraction of query tokens found in the content or tags (0..=1).
///
/// Substring matching is intentional: it keeps `pool` matching
/// `connection_pool`. It also means short tokens can produce false positives,
/// which is why this score only *boosts* semantic similarity and never decides
/// a result on its own.
///
/// # Examples
///
/// ```
/// use opencode_mem::store::{keyword_score, tokenize_query_text};
///
/// let tokens = tokenize_query_text("pool settings");
/// assert_eq!(keyword_score(&tokens, "the connection_pool settings", &[]), 1.0);
/// assert_eq!(keyword_score(&tokens, "unrelated text", &[]), 0.0);
/// ```
pub fn keyword_score(
    tokens: &[String],
    content_lower: &str,
    tags: &[String],
) -> f32 {
    if tokens.is_empty() {
        return 0.0;
    }
    let mut matches = 0usize;
    for token in tokens {
        if content_lower.contains(token)
            || tags
                .iter()
                .any(|tag| tag.contains(token))
        {
            matches += 1;
        }
    }
    matches as f32 / tokens.len() as f32
}

/// Fraction of query tokens that overlap a tag in either direction.
///
/// This is a separate, stronger signal than [`keyword_score`]: tags are
/// user-authored, so `rust` matching `rust-lang` is more meaningful than the
/// same substring appearing in prose.
///
/// # Examples
///
/// ```
/// use opencode_mem::store::{exact_tag_boost, tokenize_query_text};
///
/// let tokens = tokenize_query_text("rust async");
/// let tags = vec!["rust".to_string()];
/// assert_eq!(exact_tag_boost(&tokens, &tags), 0.5);
/// ```
pub fn exact_tag_boost(
    tokens: &[String],
    tags: &[String],
) -> f32 {
    if tokens.is_empty() || tags.is_empty() {
        return 0.0;
    }
    let matches = tokens
        .iter()
        .filter(|token| {
            tags.iter().any(|tag| {
                tag.contains(token.as_str()) || token.contains(tag)
            })
        })
        .count();
    matches as f32 / tokens.len().max(1) as f32
}

/// Split a comma-separated tag list, trim and lowercase each tag.
///
/// Empty entries are dropped. This is the format stored in `memories.tags`
/// (a single comma-joined string) and accepted by `--tags`.
///
/// # Examples
///
/// ```
/// use opencode_mem::store::normalize_tags;
///
/// assert_eq!(
///     normalize_tags(" Rust, , SQLite "),
///     vec!["rust".to_string(), "sqlite".to_string()]
/// );
/// ```
pub fn normalize_tags(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|tag| tag.trim().to_lowercase())
        .filter(|tag| !tag.is_empty())
        .collect()
}

/// Keep at most `max` Unicode scalar values, ignoring grapheme clusters.
///
/// Used for human-readable previews where splitting a combining mark is
/// acceptable. For byte-bounded payloads use [`truncate_utf8`].
///
/// # Examples
///
/// ```
/// use opencode_mem::store::truncate_chars;
///
/// assert_eq!(truncate_chars("héllo", 2), "hé");
/// assert_eq!(truncate_chars("hi", 10), "hi");
/// ```
pub fn truncate_chars(
    text: &str,
    max: usize,
) -> String {
    text.chars().take(max).collect()
}

pub fn utf8_len(text: &str) -> usize {
    text.len()
}

/// Truncate to at most `max` **bytes** without splitting a UTF-8 sequence.
///
/// The marker is included inside the budget, so the result never exceeds
/// `max` bytes and never contains a replacement character. This matters when a
/// truncated preview is embedded or sent to an LLM: invalid UTF-8 would be
/// rejected by both.
///
/// # Examples
///
/// ```
/// use opencode_mem::store::truncate_utf8;
///
/// // The marker counts towards the byte budget, so the space is dropped.
/// assert_eq!(truncate_utf8("hello world", 8, "…"), "hello…");
/// // `é` is two bytes; the function backs off to a char boundary.
/// assert_eq!(truncate_utf8("café", 4, ""), "caf");
/// assert_eq!(truncate_utf8("short", 10, "…"), "short");
/// ```
pub fn truncate_utf8(
    text: &str,
    max: usize,
    marker: &str,
) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let marker_len = marker.len();
    let target = max.saturating_sub(marker_len);
    let mut end = target.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{marker}", &text[..end])
}
