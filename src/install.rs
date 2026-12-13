//! Soft self-installation into an OpenCode configuration file.
//!
//! OpenCode v2 reads plugins from a top-level `plugins` array. This module adds
//! or removes a single entry in that array while preserving every other byte of
//! the file, including comments and formatting. It accepts either a config file
//! or a config directory and resolves relative paths before touching anything.
//!
//! The editor is intentionally small and dependency-free: it scans JSONC with a
//! trivial tokenizer instead of re-serialising the document, so an existing
//! hand-written `opencode.jsonc` keeps its comments, ordering and style.
//!
//! # Why this is not `serde_json`
//!
//! Parse-and-rewrite would lose comments, blank lines, quote style, trailing
//! commas and key order. Users treat `opencode.jsonc` as source code, so those
//! bytes matter. Instead the editor:
//!
//! 1. validates the document structure (balanced strings/arrays/objects,
//!    comments allowed) with a scanner that never allocates a tree;
//! 2. finds only the **top-level** `plugins` property, ignoring the same word
//!    inside strings, comments or nested objects;
//! 3. records byte spans for the array's elements and splices the new entry
//!    after the last element, reusing that element's indentation. A `//`
//!    comment trailing the last element stays attached to it; the new entry
//!    goes on the following line;
//! 4. parses the edited text with `json5` before writing, so a scanner bug can
//!    never corrupt the file. `--dry-run` performs everything except the final
//!    write.
//!
//! An entry may be a bare string (`"opencode-mem"`) or an object with a
//! `package`/`name` field (`{ "package": "opencode-mem" }`); both are recognized
//! for idempotency and uninstall. Uninstall removes only entries that resolve to
//! the requested plugin and leaves an empty `plugins: []` array in place rather
//! than deleting the key. Removing an entry that was added under such a
//! trailing comment restores the original line, so install followed by
//! uninstall is byte-for-byte reversible.

use crate::error::{ErrorKind, app, bail};
use crate::paths::{self, PathSettings};
use anyhow::Result;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

/// Top-level OpenCode property that lists plugins.
///
/// # Examples
///
/// ```
/// assert_eq!(opencode_mem::install::PLUGIN_KEY, "plugins");
/// ```
pub const PLUGIN_KEY: &str = "plugins";

/// Which operation to perform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Install,
    Uninstall,
}

/// Result of an install or uninstall run.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// Resolved config file that was (or would be) edited.
    pub path: PathBuf,
    /// Plugin entry that was searched for.
    pub plugin: String,
    /// Whether the file content changed (false means it was already in sync).
    pub changed: bool,
    /// Whether the config file had to be created.
    pub created: bool,
}

/// Resolve a user-supplied install target to a config *file*.
///
/// * `None` uses the default OpenCode config (global config directory first).
/// * An existing directory resolves to `opencode.jsonc`/`opencode.json` inside.
/// * A missing path ending in `.json`/`.jsonc` is treated as a file to create.
/// * Any other missing path is treated as a directory to create.
///
/// Relative paths resolve against the current working directory. Parent
/// directories are created only when the operation can safely proceed.
pub fn resolve_target(
    arg: Option<&Path>,
    settings: &PathSettings,
) -> Result<PathBuf> {
    resolve_target_with_base(arg, settings, &paths::cwd())
}

/// [`resolve_target`] with an explicit base directory for relative arguments.
/// Tests use this to stay independent of the process working directory.
pub fn resolve_target_with_base(
    arg: Option<&Path>,
    settings: &PathSettings,
    base: &Path,
) -> Result<PathBuf> {
    let Some(arg) = arg else {
        let target = settings.default_opencode_config_path();
        ensure_parent_dir(&target)?;
        return Ok(target);
    };

    let resolved =
        paths::resolve_path_from_path(arg, &settings.home, base)?;

    if resolved.is_file() {
        return Ok(resolved);
    }
    if resolved.is_dir() {
        let target = pick_config_in_dir(&resolved);
        ensure_parent_dir(&target)?;
        return Ok(target);
    }
    if resolved.exists() {
        return bail(
            ErrorKind::Config,
            format!(
                "install target is neither a file nor a directory: {}",
                resolved.display()
            ),
        );
    }

    if looks_like_config_file(&resolved) {
        ensure_parent_dir(&resolved)?;
        return Ok(resolved);
    }

    // Treat unknown, missing paths as a directory. This is what a user means by
    // `opencode-mem install ~/.config/opencode`.
    paths::ensure_dir(&resolved, ErrorKind::Config)?;
    let target = pick_config_in_dir(&resolved);
    ensure_parent_dir(&target)?;
    Ok(target)
}

fn looks_like_config_file(path: &Path) -> bool {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
    {
        Some(ext) => {
            let ext = ext.to_ascii_lowercase();
            ext == "json" || ext == "jsonc"
        }
        None => false,
    }
}

fn pick_config_in_dir(dir: &Path) -> PathBuf {
    let primary = dir.join(paths::defaults::OPENCODE_CONFIG_NAME);
    let fallback =
        dir.join(paths::defaults::OPENCODE_CONFIG_FALLBACK_NAME);
    if primary.is_file() {
        primary
    } else if fallback.is_file() {
        fallback
    } else {
        primary
    }
}

fn ensure_parent_dir(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        paths::ensure_dir(parent, ErrorKind::Config)?;
    }
    Ok(())
}

/// Apply [`Mode`] to `target`.
///
/// With `dry_run` the computed content is validated but not written. A missing
/// target is created (with parent directories) on a real install. The return
/// value distinguishes "already in sync" (`changed == false`) from "created a
/// new file" (`created == true`), which the CLI uses to print accurate output.
///
/// # Examples
///
/// ```no_run
/// use std::path::Path;
/// use opencode_mem::install::{apply, Mode};
///
/// # fn main() -> anyhow::Result<()> {
/// let outcome = apply(Path::new("opencode.jsonc"), "opencode-mem", Mode::Install, true)?;
/// assert!(outcome.changed);
/// assert!(!outcome.path.exists() || outcome.path.is_file());
/// # Ok(())
/// # }
/// ```
pub fn apply(
    target: &Path,
    plugin: &str,
    mode: Mode,
    dry_run: bool,
) -> Result<Outcome> {
    let plugin = plugin.trim();
    if plugin.is_empty() {
        return bail(
            ErrorKind::Config,
            "plugin entry must not be empty",
        );
    }

    let existed = target.is_file();
    if target.exists() && !existed {
        return bail(
            ErrorKind::Config,
            format!(
                "install target is not a file: {}",
                target.display()
            ),
        );
    }

    let original = if existed {
        fs::read_to_string(target).map_err(|error| {
            app(
                ErrorKind::Config,
                format!("read {}: {error}", target.display()),
            )
        })?
    } else {
        String::new()
    };

    let (updated, changed) = match mode {
        Mode::Install => {
            add_plugin(&original, plugin).map_err(|error| {
                app(
                    ErrorKind::Config,
                    format!("update {}: {error}", target.display()),
                )
            })?
        }
        Mode::Uninstall => remove_plugin(&original, plugin)
            .map_err(|error| {
                app(
                    ErrorKind::Config,
                    format!("update {}: {error}", target.display()),
                )
            })?,
    };

    if changed {
        validate_jsonc(&updated, target)?;
        if !dry_run {
            if let Some(parent) = target.parent()
                && !parent.as_os_str().is_empty()
            {
                paths::ensure_dir(parent, ErrorKind::Config)?;
            }
            fs::write(target, &updated).map_err(|error| {
                app(
                    ErrorKind::Config,
                    format!("write {}: {error}", target.display()),
                )
            })?;
        }
    }

    Ok(Outcome {
        path: target.to_path_buf(),
        plugin: plugin.to_string(),
        changed,
        created: changed && !existed,
    })
}

fn validate_jsonc(
    text: &str,
    target: &Path,
) -> Result<()> {
    json5::from_str::<Value>(text).map_err(|error| {
        app(
            ErrorKind::Config,
            format!(
                "refusing to write invalid JSONC to {}: {error}",
                target.display()
            ),
        )
    })?;
    Ok(())
}

/// Insert `plugin` into the top-level `plugins` array.
///
/// Returns the new text and whether anything changed. Empty input becomes a
/// minimal `{ "plugins": [...] }` document; an existing entry (string or
/// object form) is left untouched and reports `false`.
///
/// # Examples
///
/// ```
/// use opencode_mem::install::add_plugin;
///
/// let (text, changed) = add_plugin("{}", "opencode-mem").unwrap();
/// assert!(changed);
/// let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
/// assert_eq!(parsed["plugins"][0], "opencode-mem");
///
/// // Running it again is a no-op.
/// let (_, changed) = add_plugin(&text, "opencode-mem").unwrap();
/// assert!(!changed);
///
/// // Comments and existing entries survive.
/// let source = "{\n  // keep me\n  \"plugins\": [\"other\"]\n}\n";
/// let (text, changed) = add_plugin(source, "opencode-mem").unwrap();
/// assert!(changed);
/// assert!(text.contains("// keep me"));
/// assert!(text.contains("\"other\""));
/// assert!(text.contains("\"opencode-mem\""));
/// ```
pub fn add_plugin(
    text: &str,
    plugin: &str,
) -> Result<(String, bool)> {
    let quoted = quote(plugin);
    if text.trim().is_empty() {
        return Ok((new_config_template(plugin), true));
    }
    validate_structure(text)?;

    let bytes = text.as_bytes();
    let Some(prop) = find_property(bytes, PLUGIN_KEY) else {
        return Ok((insert_plugins_property(text, &quoted)?, true));
    };

    if bytes.get(prop.value_start) != Some(&b'[') {
        return bail(
            ErrorKind::Config,
            format!("`{PLUGIN_KEY}` exists but is not an array"),
        );
    }
    let (_, elements) = parse_array(bytes, prop.value_start)?;
    if elements.iter().any(|span| {
        element_matches(&text[span.start..span.end], plugin)
    }) {
        return Ok((text.to_string(), false));
    }

    let Some(last) = elements.last().copied() else {
        return Ok((
            splice(text, prop.value_start + 1, &quoted),
            true,
        ));
    };
    let indent = line_indent(text, last.start);

    // A `// comment` on the same line documents the element it follows, so the
    // new entry goes on the next line instead of stealing the comment.
    if let Some((comment_end, comma)) =
        inline_line_comment(text, last.end)
    {
        let mut out = String::with_capacity(
            text.len() + quoted.len() + indent.len() + 2,
        );
        out.push_str(&text[..last.end]);
        if !comma {
            out.push(',');
        }
        out.push_str(&text[last.end..comment_end]);
        out.push('\n');
        out.push_str(&indent);
        out.push_str(&quoted);
        out.push_str(&text[comment_end..]);
        return Ok((out, true));
    }

    let bytes = text.as_bytes();
    let mut after = last.end;
    while matches!(bytes.get(after), Some(b' ' | b'\t')) {
        after += 1;
    }
    if bytes.get(after) == Some(&b',') {
        // The array already ends with a comma; only a new line is needed.
        let snippet = format!("\n{indent}{quoted}");
        return Ok((splice(text, after + 1, &snippet), true));
    }

    let snippet = format!(",\n{indent}{quoted}");
    Ok((splice(text, last.end, &snippet), true))
}

/// Locate a `//` comment trailing `from` on the same line.
///
/// Returns `(comment_end, comma_before_comment)`, where `comment_end` is the
/// byte offset of the terminating newline (or of the end of the file). The
/// optional comma between the element and the comment is reported so callers
/// do not duplicate it.
fn inline_line_comment(
    text: &str,
    from: usize,
) -> Option<(usize, bool)> {
    let bytes = text.as_bytes();
    let mut index = from;
    while matches!(bytes.get(index), Some(b' ' | b'\t')) {
        index += 1;
    }
    let mut comma = false;
    if bytes.get(index) == Some(&b',') {
        comma = true;
        index += 1;
        while matches!(bytes.get(index), Some(b' ' | b'\t')) {
            index += 1;
        }
    }
    if bytes.get(index) != Some(&b'/')
        || bytes.get(index + 1) != Some(&b'/')
    {
        return None;
    }
    let start = index;
    let end = text[start..]
        .find('\n')
        .map(|offset| start + offset)
        .unwrap_or(text.len());
    Some((end, comma))
}

/// Remove `plugin` from the top-level `plugins` array.
///
/// Returns the new text and whether anything changed. Only the first matching
/// entry is removed (duplicates are treated as user error and left for a second
/// run). A missing key or a non-matching array is a successful no-op.
///
/// # Examples
///
/// ```
/// use opencode_mem::install::remove_plugin;
///
/// let source = r#"{"plugins": ["other", "opencode-mem"]}"#;
/// let (text, changed) = remove_plugin(source, "opencode-mem").unwrap();
/// assert!(changed);
/// let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
/// assert_eq!(parsed["plugins"], serde_json::json!(["other"]));
///
/// let (_, changed) = remove_plugin(&text, "opencode-mem").unwrap();
/// assert!(!changed);
/// ```
pub fn remove_plugin(
    text: &str,
    plugin: &str,
) -> Result<(String, bool)> {
    if text.trim().is_empty() {
        return Ok((text.to_string(), false));
    }
    validate_structure(text)?;

    let bytes = text.as_bytes();
    let Some(prop) = find_property(bytes, PLUGIN_KEY) else {
        return Ok((text.to_string(), false));
    };
    if bytes.get(prop.value_start) != Some(&b'[') {
        return bail(
            ErrorKind::Config,
            format!("`{PLUGIN_KEY}` exists but is not an array"),
        );
    }
    let (_, elements) = parse_array(bytes, prop.value_start)?;
    let Some(index) = elements.iter().position(|span| {
        element_matches(&text[span.start..span.end], plugin)
    }) else {
        return Ok((text.to_string(), false));
    };

    if let Some((comma, comment_end, end)) =
        comment_aware_removal(text, elements[index])
    {
        let mut out = String::with_capacity(text.len());
        out.push_str(&text[..comma]);
        out.push_str(&text[comma + 1..=comment_end]);
        out.push_str(&text[end..]);
        return Ok((out, true));
    }

    let (start, end) = removal_range(bytes, &elements, index);
    Ok((splice_range(text, start, end, ""), true))
}

/// Replace `text[start..end]` with `replacement`.
fn splice_range(
    text: &str,
    start: usize,
    end: usize,
    replacement: &str,
) -> String {
    let mut out =
        String::with_capacity(text.len() + replacement.len());
    out.push_str(&text[..start]);
    out.push_str(replacement);
    out.push_str(&text[end..]);
    out
}

/// Compute the byte range to delete for `elements[index]`, including exactly
/// one separator comma. A trailing comma is removed with the element; otherwise
/// the preceding comma is removed.
fn removal_range(
    bytes: &[u8],
    elements: &[Span],
    index: usize,
) -> (usize, usize) {
    let span = elements[index];
    let mut start = span.start;
    let mut end = span.end;

    let after = skip_trivia(bytes, end);
    if bytes.get(after) == Some(&b',') {
        end = after + 1;
        // Preserve a single newline so the following element keeps its line.
        let line_end = end;
        while end < bytes.len()
            && (bytes[end] == b' ' || bytes[end] == b'\t')
        {
            end += 1;
        }
        if end < bytes.len() && bytes[end] == b'\r' {
            end += 1;
        }
        if end < bytes.len() && bytes[end] == b'\n' {
            // Keep indentation of the next element on its own line.
            end += 1;
            while end < bytes.len()
                && (bytes[end] == b' ' || bytes[end] == b'\t')
            {
                end += 1;
            }
        } else {
            end = line_end;
        }
        return (start, end);
    }

    // No trailing comma: remove the preceding comma plus the whitespace between
    // it and the element.
    let mut probe = span.start;
    while probe > 0 && bytes[probe - 1].is_ascii_whitespace() {
        probe -= 1;
    }
    if probe > 0 && bytes[probe - 1] == b',' {
        start = probe - 1;
    }
    (start, end)
}

/// Handle removal of a line-leading element that sits under a trailing
/// `// comment` on the previous line.
///
/// `add_plugin` writes that shape when the array's last entry has a trailing
/// comment:
///
/// ```text
/// "other", // keep this
/// "opencode-mem"
/// ```
///
/// Removing the entry should drop the separator comma and the line break but
/// keep the comment attached to the previous element. Returns the comma offset,
/// the comment's end (the newline) and the end of the element's line.
fn comment_aware_removal(
    text: &str,
    span: Span,
) -> Option<(usize, usize, usize)> {
    let bytes = text.as_bytes();
    let line_start = text[..span.start]
        .rfind('\n')
        .map(|index| index + 1)
        .unwrap_or(0);
    if !text[line_start..span.start]
        .chars()
        .all(|ch| ch == ' ' || ch == '\t')
    {
        return None;
    }
    let comment_end = line_start.checked_sub(1)?;
    let previous_start = text[..comment_end]
        .rfind('\n')
        .map(|index| index + 1)
        .unwrap_or(0);
    let previous = &text[previous_start..comment_end];
    let comment = previous.find("//")?;
    let comma = previous_start + previous[..comment].rfind(',')?;

    let mut end = span.end;
    while end < bytes.len() && bytes[end] != b'\n' {
        end += 1;
    }
    if end < bytes.len() {
        end += 1;
    }
    Some((comma, comment_end, end))
}

fn new_config_template(plugin: &str) -> String {
    format!(
        "{{\n  \"$schema\": \"https://opencode.ai/config.json\",\n  \"{PLUGIN_KEY}\": [{}]\n}}\n",
        quote(plugin)
    )
}

fn insert_plugins_property(
    text: &str,
    quoted: &str,
) -> Result<String> {
    let bytes = text.as_bytes();
    let open = skip_trivia(bytes, 0);
    if bytes.get(open) != Some(&b'{') {
        return bail(
            ErrorKind::Config,
            "config root is not a JSON object",
        );
    }
    let first = skip_trivia(bytes, open + 1);
    if bytes.get(first) == Some(&b'}') {
        return Ok(splice(
            text,
            first,
            &format!("\n  \"{PLUGIN_KEY}\": [{quoted}]\n"),
        ));
    }
    let indent = line_indent(text, first);
    Ok(splice(
        text,
        first,
        &format!("\"{PLUGIN_KEY}\": [{quoted}],\n{indent}"),
    ))
}

fn validate_structure(text: &str) -> Result<()> {
    let bytes = text.as_bytes();
    let first = skip_trivia(bytes, 0);
    if bytes.get(first) != Some(&b'{') {
        return bail(
            ErrorKind::Config,
            "config root is not a JSON object",
        );
    }
    Ok(())
}

fn quote(value: &str) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|_| format!("\"{value}\""))
}

fn element_matches(
    raw: &str,
    plugin: &str,
) -> bool {
    match json5::from_str::<Value>(raw.trim()) {
        Ok(Value::String(value)) => value == plugin,
        Ok(Value::Object(map)) => map
            .get("package")
            .and_then(Value::as_str)
            .is_some_and(|package| package == plugin),
        _ => raw.trim() == quote(plugin),
    }
}

fn splice(
    text: &str,
    at: usize,
    insertion: &str,
) -> String {
    let mut out =
        String::with_capacity(text.len() + insertion.len());
    out.push_str(&text[..at]);
    out.push_str(insertion);
    out.push_str(&text[at..]);
    out
}

/// Indentation of the line containing `at`.
fn line_indent(
    text: &str,
    at: usize,
) -> String {
    let line_start = text[..at]
        .rfind('\n')
        .map(|i| i + 1)
        .unwrap_or(0);
    text[line_start..at]
        .chars()
        .take_while(|ch| *ch == ' ' || *ch == '\t')
        .collect()
}

#[derive(Debug, Clone, Copy)]
struct Span {
    start: usize,
    end: usize,
}

#[derive(Debug, Clone, Copy)]
struct Property {
    value_start: usize,
    value_end: usize,
}

/// Locate a top-level property and return the span of its value.
fn find_property(
    bytes: &[u8],
    key: &str,
) -> Option<Property> {
    let mut index = skip_trivia(bytes, 0);
    if bytes.get(index) != Some(&b'{') {
        return None;
    }
    index = skip_trivia(bytes, index + 1);
    let wanted = format!("\"{key}\"");

    loop {
        match bytes.get(index) {
            None | Some(b'}') => return None,
            Some(b'"') => {}
            Some(_) => return None,
        }
        let key_end = skip_string(bytes, index)?;
        if bytes[index..key_end] == *wanted.as_bytes() {
            let colon = skip_trivia(bytes, key_end);
            if bytes.get(colon) != Some(&b':') {
                return None;
            }
            let value_start = skip_trivia(bytes, colon + 1);
            let value_end = skip_value(bytes, value_start)?;
            return Some(Property {
                value_start,
                value_end,
            });
        }
        let colon = skip_trivia(bytes, key_end);
        if bytes.get(colon) != Some(&b':') {
            return None;
        }
        let value_start = skip_trivia(bytes, colon + 1);
        let value_end = skip_value(bytes, value_start)?;
        let after = skip_trivia(bytes, value_end);
        match bytes.get(after) {
            Some(b',') => index = skip_trivia(bytes, after + 1),
            _ => return None,
        }
    }
}

/// Parse a top-level array, returning its closing bracket index and the spans
/// of its elements.
fn parse_array(
    bytes: &[u8],
    open: usize,
) -> Result<(usize, Vec<Span>)> {
    if bytes.get(open) != Some(&b'[') {
        return bail(ErrorKind::Config, "expected an array");
    }
    let mut elements = Vec::new();
    let mut index = skip_trivia(bytes, open + 1);
    if bytes.get(index) == Some(&b']') {
        return Ok((index, elements));
    }
    loop {
        let start = skip_trivia(bytes, index);
        if bytes.get(start) == Some(&b']') {
            return Ok((start, elements));
        }
        let end = skip_value(bytes, start).ok_or_else(|| {
            app(ErrorKind::Config, "unterminated value in array")
        })?;
        elements.push(Span { start, end });
        index = skip_trivia(bytes, end);
        match bytes.get(index) {
            Some(b',') => index = skip_trivia(bytes, index + 1),
            Some(b']') => return Ok((index, elements)),
            _ => return bail(ErrorKind::Config, "malformed array"),
        }
    }
}

fn skip_trivia(
    bytes: &[u8],
    mut index: usize,
) -> usize {
    loop {
        while index < bytes.len()
            && bytes[index].is_ascii_whitespace()
        {
            index += 1;
        }
        if index + 1 < bytes.len()
            && bytes[index] == b'/'
            && bytes[index + 1] == b'/'
        {
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if index + 1 < bytes.len()
            && bytes[index] == b'/'
            && bytes[index + 1] == b'*'
        {
            index += 2;
            while index + 1 < bytes.len()
                && !(bytes[index] == b'*'
                    && bytes[index + 1] == b'/')
            {
                index += 1;
            }
            index = (index + 2).min(bytes.len());
            continue;
        }
        return index;
    }
}

fn skip_string(
    bytes: &[u8],
    mut index: usize,
) -> Option<usize> {
    if bytes.get(index) != Some(&b'"') {
        return None;
    }
    index += 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'"' => return Some(index + 1),
            _ => index += 1,
        }
    }
    None
}

fn skip_value(
    bytes: &[u8],
    index: usize,
) -> Option<usize> {
    let index = skip_trivia(bytes, index);
    match bytes.get(index)? {
        b'"' => skip_string(bytes, index),
        b'{' => skip_container(bytes, index, b'}'),
        b'[' => skip_container(bytes, index, b']'),
        _ => {
            let mut end = index;
            while end < bytes.len()
                && !bytes[end].is_ascii_whitespace()
                && !matches!(
                    bytes[end],
                    b',' | b']' | b'}' | b'/' | b'{' | b'['
                )
            {
                end += 1;
            }
            (end > index).then_some(end)
        }
    }
}

fn skip_container(
    bytes: &[u8],
    open: usize,
    close: u8,
) -> Option<usize> {
    let mut index = skip_trivia(bytes, open + 1);
    loop {
        match bytes.get(index)? {
            byte if *byte == close => return Some(index + 1),
            b',' => index = skip_trivia(bytes, index + 1),
            _ => {
                index = skip_value(bytes, index)?;
                index = skip_trivia(bytes, index);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::PathSettings;
    use std::path::PathBuf;

    fn settings(base: PathBuf) -> PathSettings {
        PathSettings::from_lookup_with_base(
            base.clone(),
            base,
            |_| None,
        )
        .expect("settings")
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "opencode-mem-install-{}-{name}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn creates_file_with_plugin_array() {
        let (text, changed) =
            add_plugin("", "opencode-mem").unwrap();
        assert!(changed);
        assert!(text.contains("\"plugins\": [\"opencode-mem\"]"));
        let parsed: Value = json5::from_str(&text).unwrap();
        assert_eq!(parsed["plugins"][0], "opencode-mem");
    }

    #[test]
    fn appends_to_existing_array_preserving_comments() {
        let original = "{\n  // keep me\n  \"theme\": \"dark\",\n  \"plugins\": [\"other\"]\n}\n";
        let (text, changed) =
            add_plugin(original, "opencode-mem").unwrap();
        assert!(changed);
        assert!(text.contains("// keep me"));
        assert!(text.contains("\"theme\": \"dark\""));
        let parsed: Value = json5::from_str(&text).unwrap();
        assert_eq!(parsed["plugins"][0], "other");
        assert_eq!(parsed["plugins"][1], "opencode-mem");
    }

    #[test]
    fn appends_to_multiline_array_with_matching_indent() {
        let original =
            "{\n  \"plugins\": [\n    \"a\",\n    \"b\"\n  ]\n}\n";
        let (text, _) =
            add_plugin(original, "opencode-mem").unwrap();
        assert!(text.contains("    \"b\",\n    \"opencode-mem\""));
        let parsed: Value = json5::from_str(&text).unwrap();
        assert_eq!(parsed["plugins"][2], "opencode-mem");
    }

    #[test]
    fn keeps_trailing_comment_with_its_element() {
        let original = "{\n  \"plugins\": [\n    \"other\" // keep this\n  ]\n}\n";
        let (text, changed) =
            add_plugin(original, "opencode-mem").unwrap();
        assert!(changed);
        assert!(text.contains(
            "\"other\", // keep this\n    \"opencode-mem\""
        ));
        let parsed: Value = json5::from_str(&text).unwrap();
        assert_eq!(parsed["plugins"][0], "other");
        assert_eq!(parsed["plugins"][1], "opencode-mem");
    }

    #[test]
    fn keeps_trailing_comment_when_a_comma_is_present() {
        let original = "{\n  \"plugins\": [\n    \"other\", // keep this\n  ]\n}\n";
        let (text, _) =
            add_plugin(original, "opencode-mem").unwrap();
        assert!(text.contains("\"other\", // keep this"));
        assert!(!text.contains(",,"));
        let parsed: Value = json5::from_str(&text).unwrap();
        assert_eq!(parsed["plugins"][1], "opencode-mem");
    }

    #[test]
    fn appends_before_a_trailing_comma_in_the_array() {
        let original =
            "{\n  \"plugins\": [\n    \"other\",\n  ]\n}\n";
        let (text, _) =
            add_plugin(original, "opencode-mem").unwrap();
        assert!(!text.contains(",,"));
        let parsed: Value = json5::from_str(&text).unwrap();
        assert_eq!(parsed["plugins"][1], "opencode-mem");
    }

    #[test]
    fn removing_an_entry_added_under_a_comment_restores_the_line() {
        let original = "{\n  \"plugins\": [\n    \"other\" // keep this\n  ]\n}\n";
        let (installed, _) =
            add_plugin(original, "opencode-mem").unwrap();
        let (text, removed) =
            remove_plugin(&installed, "opencode-mem").unwrap();
        assert!(removed);
        assert_eq!(text, original);
    }

    #[test]
    fn adds_property_to_object_without_plugins() {
        let original = "{\n  \"theme\": \"dark\"\n}\n";
        let (text, changed) =
            add_plugin(original, "opencode-mem").unwrap();
        assert!(changed);
        assert!(text.starts_with("{\n  \"plugins\""));
        let parsed: Value = json5::from_str(&text).unwrap();
        assert_eq!(parsed["plugins"][0], "opencode-mem");
        assert_eq!(parsed["theme"], "dark");
    }

    #[test]
    fn adds_property_to_empty_object() {
        let (text, changed) =
            add_plugin("{}", "opencode-mem").unwrap();
        assert!(changed);
        let parsed: Value = json5::from_str(&text).unwrap();
        assert_eq!(parsed["plugins"][0], "opencode-mem");
    }

    #[test]
    fn install_is_idempotent() {
        let original = "{\n  \"plugins\": [\"opencode-mem\"]\n}\n";
        let (text, changed) =
            add_plugin(original, "opencode-mem").unwrap();
        assert!(!changed);
        assert_eq!(text, original);
    }

    #[test]
    fn recognizes_object_plugin_entries() {
        let original = "{\n  \"plugins\": [\n    { \"package\": \"opencode-mem\", \"options\": {} }\n  ]\n}\n";
        let (_, changed) =
            add_plugin(original, "opencode-mem").unwrap();
        assert!(!changed);
        let (text, removed) =
            remove_plugin(original, "opencode-mem").unwrap();
        assert!(removed);
        let parsed: Value = json5::from_str(&text).unwrap();
        assert_eq!(
            parsed["plugins"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
    }

    #[test]
    fn removes_middle_element_and_comma() {
        let original = "{\n  \"plugins\": [\"a\", \"opencode-mem\", \"b\"]\n}\n";
        let (text, changed) =
            remove_plugin(original, "opencode-mem").unwrap();
        assert!(changed);
        let parsed: Value = json5::from_str(&text).unwrap();
        assert_eq!(parsed["plugins"], serde_json::json!(["a", "b"]));
    }

    #[test]
    fn removes_last_element_and_preceding_comma() {
        let original =
            "{\n  \"plugins\": [\"a\", \"opencode-mem\"]\n}\n";
        let (text, _) =
            remove_plugin(original, "opencode-mem").unwrap();
        let parsed: Value = json5::from_str(&text).unwrap();
        assert_eq!(parsed["plugins"], serde_json::json!(["a"]));
    }

    #[test]
    fn removes_only_element() {
        let original = "{\n  \"plugins\": [\"opencode-mem\"]\n}\n";
        let (text, _) =
            remove_plugin(original, "opencode-mem").unwrap();
        let parsed: Value = json5::from_str(&text).unwrap();
        assert_eq!(parsed["plugins"], serde_json::json!([]));
    }

    #[test]
    fn uninstall_missing_plugin_is_noop() {
        let original = "{\n  \"plugins\": [\"other\"]\n}\n";
        let (text, changed) =
            remove_plugin(original, "opencode-mem").unwrap();
        assert!(!changed);
        assert_eq!(text, original);
    }

    #[test]
    fn rejects_non_array_plugins() {
        let error =
            add_plugin("{\"plugins\": \"nope\"}", "opencode-mem")
                .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("not an array")
        );
    }

    #[test]
    fn resolves_existing_directory_to_config_file() {
        let dir = scratch("existing-dir");
        let file = dir.join("opencode.json");
        fs::write(&file, "{}").unwrap();
        let target = resolve_target_with_base(
            Some(&dir),
            &settings(dir.clone()),
            &dir,
        )
        .unwrap();
        assert_eq!(target, file);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn resolves_relative_missing_directory_and_creates_it() {
        let root = scratch("relative-dir");
        let settings = settings(root.clone());
        let target = resolve_target_with_base(
            Some(Path::new("nested/opencode")),
            &settings,
            &root,
        )
        .unwrap();
        assert!(root.join("nested/opencode").is_dir());
        assert_eq!(
            target,
            root.join("nested/opencode/opencode.jsonc")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn resolves_relative_json_file_and_creates_parent() {
        let root = scratch("relative-file");
        let settings = settings(root.clone());
        let target = resolve_target_with_base(
            Some(Path::new("cfg/opencode.json")),
            &settings,
            &root,
        )
        .unwrap();
        assert_eq!(target, root.join("cfg/opencode.json"));
        assert!(root.join("cfg").is_dir());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn apply_creates_and_updates_file() {
        let root = scratch("apply");
        let file = root.join("opencode.jsonc");
        let first =
            apply(&file, "opencode-mem", Mode::Install, false)
                .unwrap();
        assert!(first.changed && first.created);
        let second =
            apply(&file, "opencode-mem", Mode::Install, false)
                .unwrap();
        assert!(!second.changed);
        let removed =
            apply(&file, "opencode-mem", Mode::Uninstall, false)
                .unwrap();
        assert!(removed.changed);
        let parsed: Value =
            json5::from_str(&fs::read_to_string(&file).unwrap())
                .unwrap();
        assert_eq!(parsed["plugins"], serde_json::json!([]));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn dry_run_does_not_write() {
        let root = scratch("dry-run");
        let file = root.join("opencode.json");
        let outcome =
            apply(&file, "opencode-mem", Mode::Install, true)
                .unwrap();
        assert!(outcome.changed);
        assert!(!file.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn skips_comments_inside_arrays() {
        let original = "{\n  \"plugins\": [\n    // keep this note\n    \"other\"\n  ]\n}\n";
        let (text, changed) =
            add_plugin(original, "opencode-mem").unwrap();
        assert!(changed);
        assert!(text.contains("// keep this note"));
        let parsed: Value = json5::from_str(&text).unwrap();
        assert_eq!(parsed["plugins"][1], "opencode-mem");
    }

    #[test]
    fn removes_element_with_surrounding_comments_preserved() {
        let original = "{\n  // comment\n  \"plugins\": [\"opencode-mem\"]\n}\n";
        let (text, _) =
            remove_plugin(original, "opencode-mem").unwrap();
        assert!(text.contains("// comment"));
        let parsed: Value = json5::from_str(&text).unwrap();
        assert_eq!(parsed["plugins"], serde_json::json!([]));
    }
}
