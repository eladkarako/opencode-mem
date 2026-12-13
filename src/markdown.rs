//! Markdown vault backend: plain `.md` files are the source of truth, SQLite is
//! a rebuildable semantic index.
//!
//! # Why a second backend
//!
//! Some users want their memories in a notes vault they can read, edit and
//! version-control. With `memoryBackend: "markdown"` every `add`/`update` writes
//! a Markdown file with YAML-ish front matter, and the SQLite row carries the
//! file's relative path in `metadata.markdownRelPath`.
//!
//! # Trust model
//!
//! The vault is user-editable, so it is treated as untrusted input:
//!
//! * a stored relative path is rejected if it is absolute or contains `..`, so
//!   a hand-edited `markdownRelPath` cannot write outside the vault;
//! * notes are sanitized like any other memory (private tags and credentials)
//!   before they are indexed;
//! * `reindex` rebuilds vectors from the files, and `watch` re-indexes on change,
//!   so editing a note in an editor is a supported workflow.
//!
//! Front matter is parsed with a deliberately small scalar reader rather than a
//! full YAML dependency. Values are either strings, numbers, booleans, JSON
//! arrays or JSON objects; anything else is kept as a string.

use crate::config::Config;
use crate::privacy::{
    is_fully_private, sanitize_json_value, sanitize_memory_content,
};
use crate::store::{AddMemoryInput, MemoryRecord, Store};
use crate::tags::TagInfo;
use anyhow::{Context, Result};
use notify::{RecursiveMode, Watcher};
use rayon::prelude::*;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

/// Resolve the safe on-disk path for a memory. Returns `None` when the backend
/// is not Markdown or the recorded relative path escapes the vault.
///
/// The component check allows only `Normal` and `.` parts. A path such as
/// `notes/2026/idea.md` is accepted; `../secrets.md`, `/etc/passwd` and a
/// Windows prefix are rejected, which is what makes the vault boundary hold
/// even after a user edits the database.
pub fn memory_file_path(
    config: &Config,
    metadata: Option<&str>,
) -> Option<PathBuf> {
    let vault = PathBuf::from(config.markdown_path.as_ref()?);
    let value: Value =
        metadata.and_then(|text| serde_json::from_str(text).ok())?;
    let relative = value.get("markdownRelPath")?.as_str()?;
    let path = Path::new(relative);
    if path.is_absolute()
        || !path.components().all(|component| {
            matches!(
                component,
                std::path::Component::Normal(_)
                    | std::path::Component::CurDir
            )
        })
    {
        return None;
    }
    Some(vault.join(path))
}

pub fn remove_memory_file(
    config: &Config,
    metadata: Option<&str>,
) -> Result<()> {
    if let Some(path) = memory_file_path(config, metadata) {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("remove {}", path.display())
                });
            }
        }
    }
    Ok(())
}

/// Write (or overwrite) the Markdown file for one memory.
///
/// Front matter is emitted by hand, in a fixed key order, so diffs stay stable.
/// The body keeps the memory content verbatim. The file name comes from
/// `memory_file_path` when the record already has one (so an edited title does
/// not rename the note) and from the configured naming scheme otherwise.
pub fn write_memory_file(
    config: &Config,
    record: &MemoryRecord,
) -> Result<()> {
    let Some(vault) = &config.markdown_path else {
        return crate::error::bail_config(
            "markdownPath is not configured",
        );
    };
    let vault = PathBuf::from(vault);
    std::fs::create_dir_all(&vault)?;
    let metadata: Map<String, Value> = record
        .metadata
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default();
    let path = memory_file_path(config, record.metadata.as_deref())
        .unwrap_or_else(|| {
            vault.join(
                config
                    .paths
                    .markdown_file_name(&record.id),
            )
        });
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut lines = vec![
        "---".to_string(),
        format!("id: {}", yaml_string(&record.id)),
    ];
    if let Some(kind) = &record.memory_type {
        lines.push(format!("type: {}", yaml_string(kind)));
    }
    let tags = record
        .tags
        .as_deref()
        .map(|text| {
            text.split(',')
                .map(|tag| tag.trim().to_string())
                .filter(|tag| !tag.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if !tags.is_empty() {
        lines.push(format!(
            "tags: {}",
            serde_json::to_string(&tags)?
        ));
    }
    lines.push(format!(
        "containerTag: {}",
        yaml_string(&record.container_tag)
    ));
    lines.push(format!("createdAt: {}", record.created_at));
    lines.push(format!("updatedAt: {}", record.updated_at));
    if let Some(source) = metadata
        .get("source")
        .and_then(|v| v.as_str())
    {
        lines.push(format!("source: {}", yaml_string(source)));
    }
    if let Some(title) = &record.display_name {
        lines.push(format!("title: {}", yaml_string(title)));
    }
    if record.is_pinned {
        lines.push("pinned: true".into());
    }
    for key in ["promptId", "sessionID"] {
        if let Some(value) = metadata
            .get(key)
            .and_then(|v| v.as_str())
            && !value.trim().is_empty()
        {
            lines.push(format!("{key}: {}", yaml_string(value)));
        }
    }
    if let Some(value) = metadata
        .get("captureTimestamp")
        .and_then(|v| v.as_i64())
    {
        lines.push(format!("captureTimestamp: {value}"));
    }
    lines.push("---".into());
    lines.push(String::new());
    lines.push(record.content.clone());
    let text = lines.join("\n");

    let parent = path.parent().unwrap_or(&vault);
    let tmp = parent.join(format!(
        ".{}.tmp-{}",
        record.id,
        std::process::id()
    ));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

fn yaml_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into())
}

#[derive(Debug, Clone, Default)]
pub struct ParsedNote {
    pub frontmatter: Map<String, Value>,
    pub body: String,
    pub has_frontmatter: bool,
}

/// Parse a Markdown note into front matter and body.
///
/// Small details that make real vaults work:
///
/// * a UTF-8 BOM is ignored;
/// * `---` must be the very first line (leading blank lines mean "no front
///   matter", matching Obsidian);
/// * the closing fence may be followed by anything (Obsidian allows a trailing
///   newline or spaces);
/// * `key: value` lines are parsed one at a time; `#` comments and blank lines
///   are skipped; a line without a colon is ignored rather than aborting.
///
/// A note without valid front matter is returned as body-only, so `reindex` can
/// still import it.
pub fn parse_note(raw: &str) -> ParsedNote {
    let text = raw
        .strip_prefix('\u{feff}')
        .unwrap_or(raw);
    if !text.starts_with("---") {
        return ParsedNote {
            frontmatter: Map::new(),
            body: text.to_string(),
            has_frontmatter: false,
        };
    }
    let rest = &text[3..];
    let rest = rest
        .strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'))
        .unwrap_or(rest);
    let Some(end) = rest.find("\n---") else {
        return ParsedNote {
            frontmatter: Map::new(),
            body: text.to_string(),
            has_frontmatter: false,
        };
    };
    let yaml = &rest[..end];
    let body_start = end + 4;
    let mut body = rest
        .get(body_start..)
        .unwrap_or("")
        .to_string();
    if let Some(trimmed) = body
        .strip_prefix("\r\n")
        .or_else(|| body.strip_prefix('\n'))
    {
        body = trimmed.to_string();
    }
    let mut frontmatter = Map::new();
    for line in yaml.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some(colon) = trimmed.find(':') else {
            continue;
        };
        let key = trimmed[..colon].trim();
        let value = trimmed[colon + 1..].trim();
        if key.is_empty() {
            continue;
        }
        frontmatter.insert(key.to_string(), parse_scalar(value));
    }
    ParsedNote {
        frontmatter,
        body,
        has_frontmatter: true,
    }
}

fn parse_scalar(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
            return value;
        }
        let items = trimmed
            .trim_start_matches('[')
            .trim_end_matches(']')
            .split(',')
            .map(|item| {
                Value::String(
                    item.trim()
                        .trim_matches(['"', '\''])
                        .to_string(),
                )
            })
            .filter(|item| {
                item.as_str()
                    .map(|v| !v.is_empty())
                    .unwrap_or(true)
            })
            .collect();
        return Value::Array(items);
    }
    if (trimmed.starts_with('"') && trimmed.ends_with('"'))
        || (trimmed.starts_with('\'') && trimmed.ends_with('\''))
    {
        let inner = &trimmed[1..trimmed.len().saturating_sub(1)];
        return Value::String(
            inner
                .replace("\\\"", "\"")
                .replace("\\\\", "\\"),
        );
    }
    if trimmed == "true" {
        return Value::Bool(true);
    }
    if trimmed == "false" {
        return Value::Bool(false);
    }
    if let Ok(number) = trimmed.parse::<i64>() {
        return json!(number);
    }
    Value::String(trimmed.to_string())
}

/// Stable memory id for a Markdown file, derived from its vault-relative path.
///
/// Backslashes are normalized to `/` first so the same note imported on Windows
/// and Linux maps to the same id. Renaming the file changes the id, which is why
/// `reindex` compares paths rather than ids when deciding what was removed.
pub fn markdown_id(relative: &str) -> String {
    format!(
        "md_{}",
        crate::config::hash16(
            relative.replace('\\', "/").as_bytes()
        )
    )
}

#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReindexReport {
    pub scanned: usize,
    pub indexed: usize,
    pub updated: usize,
    pub removed: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
}

/// Rebuild the SQLite index from the Markdown vault.
///
/// The pass is parallel (rayon) and proceeds in three phases: parse every file,
/// upsert changed notes, then remove indexed memories whose file disappeared.
/// An empty vault is a hard error on purpose: a misconfigured `markdownPath`
/// must not look like "the user deleted everything" and wipe the index.
pub fn reindex(
    store: &Store,
    current_project: &TagInfo,
) -> Result<ReindexReport> {
    let vault = store
        .config
        .markdown_path
        .as_ref()
        .map(PathBuf::from)
        .ok_or_else(|| {
            crate::error::app(
                crate::error::ErrorKind::Config,
                "markdownPath is required when memoryBackend=markdown",
            )
        })?;
    if !vault.is_dir() {
        return crate::error::bail_storage(format!(
            "markdown vault is missing or unreadable: {}",
            vault.display()
        ));
    }

    let mut files = Vec::new();
    let markdown_extension = store.config.paths.markdown_ext.clone();
    for entry in walkdir::WalkDir::new(&vault)
        .follow_links(false)
        .into_iter()
    {
        match entry {
            Ok(entry) => {
                if entry.file_type().is_file()
                    && entry
                        .path()
                        .extension()
                        .and_then(|v| v.to_str())
                        .map(|e| {
                            e.eq_ignore_ascii_case(
                                &markdown_extension,
                            )
                        })
                        .unwrap_or(false)
                {
                    files.push(entry.path().to_path_buf());
                }
            }
            Err(error) => {
                return Ok(ReindexReport {
                    errors: vec![format!("scan error: {error}")],
                    ..Default::default()
                });
            }
        }
    }
    if files.is_empty() {
        return crate::error::bail_validation(format!(
            "markdown vault contains no .{} files; refusing to delete indexed memories",
            store.config.paths.markdown_ext
        ));
    }

    let parsed: Vec<(PathBuf, String, ParsedNote)> = files
        .par_iter()
        .map(|path| {
            let relative = path
                .strip_prefix(&vault)
                .unwrap_or(path)
                .to_string_lossy()
                .to_string();
            std::fs::read_to_string(path).map(|raw| {
                (path.clone(), relative, parse_note(&raw))
            })
        })
        .filter_map(|result| result.ok())
        .collect();
    let read_errors = files.len().saturating_sub(parsed.len());
    if read_errors > 0 {
        return crate::error::bail_storage(format!(
            "{read_errors} markdown file(s) could not be read; refusing to reconcile deletions"
        ));
    }

    let mut report = ReindexReport {
        scanned: parsed.len(),
        ..Default::default()
    };
    let mut seen_ids = std::collections::HashSet::new();
    for (path, relative, note) in &parsed {
        let id = note
            .frontmatter
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| markdown_id(relative));
        seen_ids.insert(id.clone());
        let content = sanitize_memory_content(note.body.trim());
        if content.trim().is_empty() || is_fully_private(&content) {
            report.skipped += 1;
            continue;
        }
        let tags: Vec<String> = note
            .frontmatter
            .get("tags")
            .map(tags_from_value)
            .unwrap_or_default();
        let memory_type = note
            .frontmatter
            .get("type")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let container_tag = note
            .frontmatter
            .get("containerTag")
            .and_then(|v| v.as_str())
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(&current_project.tag)
            .to_string();
        let modified = std::fs::metadata(path)
            .ok()
            .and_then(|meta| meta.modified().ok())
            .and_then(|time| {
                time.duration_since(std::time::UNIX_EPOCH)
                    .ok()
            })
            .map(|duration| duration.as_millis() as i64)
            .unwrap_or_else(crate::store::now_ms);
        let created_at = note
            .frontmatter
            .get("createdAt")
            .and_then(|v| v.as_i64())
            .unwrap_or(modified);
        let updated_at = note
            .frontmatter
            .get("updatedAt")
            .and_then(|v| v.as_i64())
            .unwrap_or(modified);
        let pinned = note
            .frontmatter
            .get("pinned")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let source = note
            .frontmatter
            .get("source")
            .and_then(|v| v.as_str())
            .unwrap_or("markdown");
        let title = note
            .frontmatter
            .get("title")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let mut metadata = Map::new();
        metadata.insert("source".into(), json!(source));
        metadata.insert("markdownRelPath".into(), json!(relative));
        for key in ["promptId", "sessionID"] {
            if let Some(value) = note
                .frontmatter
                .get(key)
                .and_then(|v| v.as_str())
            {
                metadata.insert(key.into(), json!(value));
            }
        }
        if let Some(value) = note
            .frontmatter
            .get("captureTimestamp")
            .and_then(|v| v.as_i64())
        {
            metadata.insert("captureTimestamp".into(), json!(value));
        }

        match store.find_by_id(&id)? {
            Some(found) => {
                let existing = found.row;
                let existing_tags = existing
                    .tags
                    .as_deref()
                    .map(|text| {
                        text.split(',')
                            .map(|t| t.trim().to_string())
                            .filter(|t| !t.is_empty())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let existing_rel = existing
                    .metadata
                    .as_deref()
                    .and_then(|text| {
                        serde_json::from_str::<Value>(text).ok()
                    })
                    .and_then(|value| {
                        value
                            .get("markdownRelPath")
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                    });
                if existing.content == content
                    && existing_tags == tags
                    && existing.container_tag == container_tag
                    && existing.memory_type.as_deref()
                        == memory_type.as_deref()
                    && existing_rel.as_deref()
                        == Some(relative.as_str())
                {
                    report.skipped += 1;
                    continue;
                }
                store.update_memory_index_only(
                    &id,
                    Some(content),
                    Some(tags),
                    memory_type,
                    Some(metadata),
                    Some(pinned),
                )?;
                report.updated += 1;
            }
            None => {
                let mut input = AddMemoryInput {
                    id: Some(id),
                    content,
                    container_tag,
                    memory_type,
                    tags,
                    source: Some(source.into()),
                    metadata,
                    pinned,
                    created_at: Some(created_at),
                    updated_at: Some(updated_at),
                    display_name: title,
                    project_path: Some(
                        current_project.display_name.clone(),
                    ),
                    project_name: current_project
                        .project_name
                        .clone(),
                    git_repo_url: current_project
                        .git_repo_url
                        .clone(),
                    ..Default::default()
                };
                input.metadata.insert(
                    "markdownRelPath".into(),
                    json!(relative),
                );
                store.add_memory_index_only(input)?;
                report.indexed += 1;
            }
        }
    }

    // A complete scan of a nonempty vault is allowed to retire indexed rows
    // whose files disappeared. Soft-delete keeps that recoverable.
    if report.scanned > 0 {
        let indexed = store.load_all("all-projects", "", false)?;
        for found in indexed {
            if found
                .row
                .metadata
                .as_deref()
                .and_then(|text| {
                    serde_json::from_str::<Value>(text).ok()
                })
                .and_then(|value| {
                    value.get("markdownRelPath").cloned()
                })
                .is_some()
                && !seen_ids.contains(&found.row.id)
                && store.soft_delete(
                    &found.row.id,
                    Some("markdown file removed"),
                )?
            {
                report.removed += 1;
            }
        }
    }
    Ok(report)
}

fn tags_from_value(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .map(|tag| tag.trim().to_string())
            .filter(|tag| !tag.is_empty())
            .collect(),
        Value::String(text) => text
            .split(',')
            .map(|tag| {
                tag.trim()
                    .trim_matches(['"', '\''])
                    .to_string()
            })
            .filter(|tag| !tag.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

pub fn watch(
    store: &Store,
    current_project: &TagInfo,
) -> Result<()> {
    let vault = store
        .config
        .markdown_path
        .as_ref()
        .map(PathBuf::from)
        .ok_or_else(|| {
            anyhow::anyhow!("markdownPath is required")
        })?;
    let (sender, receiver) = std::sync::mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |event| {
        let _ = sender.send(event);
    })
    .context("create filesystem watcher")?;
    watcher
        .watch(&vault, RecursiveMode::Recursive)
        .with_context(|| format!("watch {}", vault.display()))?;
    eprintln!("watching {} (Ctrl+C to stop)", vault.display());
    loop {
        match receiver.recv() {
            Ok(Ok(_event)) => {
                std::thread::sleep(
                    std::time::Duration::from_millis(300),
                );
                while receiver.try_recv().is_ok() {}
                match reindex(store, current_project) {
                    Ok(report) => eprintln!(
                        "reindex: scanned={} indexed={} updated={} removed={} skipped={} errors={}",
                        report.scanned,
                        report.indexed,
                        report.updated,
                        report.removed,
                        report.skipped,
                        report.errors.len()
                    ),
                    Err(error) => {
                        eprintln!("reindex failed: {error}")
                    }
                }
            }
            Ok(Err(error)) => eprintln!("watch error: {error}"),
            Err(_) => break,
        }
    }
    Ok(())
}

#[allow(dead_code)]
fn ensure_vault(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path)?;
    Ok(())
}

#[allow(dead_code)]
fn sanitize_metadata(value: &Value) -> Value {
    sanitize_json_value(value)
}
