//! Portable JSON export/import. Works for a single scope or the whole store.
//!
//! # Format
//!
//! An export is a single JSON document with `version`, `kind`, `exportedAt`,
//! `scope`, `memoryCount` and a `memories` array. Each memory carries identity
//! columns and the user-facing content, but **not** vectors: they are recomputed
//! on import by the target machine's model. That keeps exports small and makes
//! them portable across embedding backends.
//!
//! # Idempotency
//!
//! Import upserts by the original id. Re-importing the same file updates changed
//! rows instead of duplicating them, which makes it safe to run in a loop or on
//! two machines that exchange exports. `--dry-run` performs every check and
//! reports counts without writing.
//!
//! # Safety
//!
//! Imported content is sanitized (private tags and credentials) before storage,
//! exactly like `add`. Unknown `version` values are rejected rather than guessed
//! at, because a future format might change the meaning of fields.

use crate::store::{AddMemoryInput, FoundMemory, Store};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::path::Path;

pub const EXPORT_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportMemory {
    pub id: String,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, rename = "type")]
    pub memory_type: Option<String>,
    pub container_tag: String,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub metadata: Option<Value>,
    #[serde(default)]
    pub is_pinned: bool,
    #[serde(default)]
    pub deleted_at: Option<i64>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub user_name: Option<String>,
    #[serde(default)]
    pub user_email: Option<String>,
    #[serde(default)]
    pub project_path: Option<String>,
    #[serde(default)]
    pub project_name: Option<String>,
    #[serde(default)]
    pub git_repo_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportDocument {
    pub version: u32,
    pub kind: String,
    pub exported_at: i64,
    pub scope: String,
    #[serde(default)]
    pub container_tag: Option<String>,
    pub memory_count: usize,
    pub memories: Vec<ExportMemory>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub read: usize,
    pub imported: usize,
    pub updated: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
    pub dry_run: bool,
}

/// Build an export document for one scope/container.
///
/// `scope` is `user`, `project` or `all`; `container_tag` narrows to a single
/// project/user tag. Soft-deleted rows are included only with
/// `include_deleted`, so a normal export contains what the user can still see.
pub fn export(
    store: &Store,
    scope: &str,
    container_tag: &str,
    include_deleted: bool,
) -> Result<ExportDocument> {
    let rows =
        store.load_all(scope, container_tag, include_deleted)?;
    let memories: Vec<ExportMemory> = rows
        .into_iter()
        .map(export_memory)
        .collect();
    Ok(ExportDocument {
        version: EXPORT_VERSION,
        kind: store.config.paths.export_kind.clone(),
        exported_at: crate::store::now_ms(),
        scope: scope.to_string(),
        container_tag: if container_tag.is_empty() {
            None
        } else {
            Some(container_tag.to_string())
        },
        memory_count: memories.len(),
        memories,
    })
}

fn export_memory(found: FoundMemory) -> ExportMemory {
    let row = found.row;
    ExportMemory {
        id: row.id,
        content: row.content,
        tags: row
            .tags
            .as_deref()
            .map(|text| {
                text.split(',')
                    .map(|tag| tag.trim().to_string())
                    .filter(|tag| !tag.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
        memory_type: row.memory_type,
        container_tag: row.container_tag,
        created_at: row.created_at,
        updated_at: row.updated_at,
        metadata: row
            .metadata
            .as_deref()
            .and_then(|text| serde_json::from_str(text).ok()),
        is_pinned: row.is_pinned,
        deleted_at: row.deleted_at,
        display_name: row.display_name,
        user_name: row.user_name,
        user_email: row.user_email,
        project_path: row.project_path,
        project_name: row.project_name,
        git_repo_url: row.git_repo_url,
    }
}

/// Write an export to a file, or to stdout when `path` is `None`.
///
/// Pretty-printed on purpose: exports are meant to be diffable and reviewable.
pub fn write_document(
    path: Option<&Path>,
    document: &ExportDocument,
) -> Result<()> {
    let text = serde_json::to_string_pretty(document)?;
    match path {
        Some(path) => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).ok();
            }
            std::fs::write(path, text).with_context(|| {
                format!("write export {}", path.display())
            })?;
        }
        None => println!("{text}"),
    }
    Ok(())
}

/// Import memories from an export document or a bare JSON array.
///
/// Accepts both shapes because users often hand-write a small array for bulk
/// seeding. `overwrite` controls whether an existing id is updated; without it,
/// existing ids are skipped and counted. Per-row failures are collected in
/// `errors` instead of aborting the whole import, so one bad memory does not
/// discard a 10 000-row export.
pub fn import_json(
    store: &Store,
    raw: &str,
    overwrite: bool,
    dry_run: bool,
) -> Result<ImportReport> {
    let value: Value = serde_json::from_str(raw)
        .context("import file must be JSON")?;
    let memories: Vec<ExportMemory> = if value.is_array() {
        serde_json::from_value(value)
            .context("decode memory array")?
    } else if value.get("memories").is_some() {
        let document: ExportDocument = serde_json::from_value(value)
            .context("decode export document")?;
        if document.version > EXPORT_VERSION {
            return crate::error::bail_validation(format!(
                "export version {} is newer than supported version {EXPORT_VERSION}",
                document.version
            ));
        }
        document.memories
    } else {
        return crate::error::bail_validation(
            "import file is not an opencode-mem export (missing `memories`)",
        );
    };

    let mut report = ImportReport {
        read: memories.len(),
        imported: 0,
        updated: 0,
        skipped: 0,
        errors: Vec::new(),
        dry_run,
    };
    let mut seen = HashSet::new();
    for memory in memories {
        if !seen.insert(memory.id.clone()) {
            report.skipped += 1;
            continue;
        }
        if memory.content.trim().is_empty()
            || memory.deleted_at.is_some()
        {
            report.skipped += 1;
            continue;
        }
        let existing = store.find_by_id(&memory.id)?;
        if existing.is_some() {
            if !overwrite {
                report.skipped += 1;
                continue;
            }
            if dry_run {
                report.updated += 1;
                continue;
            }
            match store.update_memory(
                &memory.id,
                Some(memory.content.clone()),
                Some(memory.tags.clone()),
                memory.memory_type.clone(),
                Some(metadata_map(memory.metadata.as_ref())),
                Some(memory.is_pinned),
            ) {
                Ok(_) => report.updated += 1,
                Err(error) => report
                    .errors
                    .push(format!("{}: {error}", memory.id)),
            }
            continue;
        }
        if dry_run {
            report.imported += 1;
            continue;
        }
        let input = AddMemoryInput {
            id: Some(memory.id.clone()),
            content: memory.content.clone(),
            container_tag: memory.container_tag.clone(),
            memory_type: memory.memory_type.clone(),
            tags: memory.tags.clone(),
            source: Some("import".into()),
            metadata: metadata_map(memory.metadata.as_ref()),
            pinned: memory.is_pinned,
            created_at: Some(memory.created_at),
            updated_at: Some(memory.updated_at),
            display_name: memory.display_name.clone(),
            user_name: memory.user_name.clone(),
            user_email: memory.user_email.clone(),
            project_path: memory.project_path.clone(),
            project_name: memory.project_name.clone(),
            git_repo_url: memory.git_repo_url.clone(),
            ..Default::default()
        };
        match store.add_memory(input) {
            Ok(outcome) if outcome.created => report.imported += 1,
            Ok(_) => report.skipped += 1,
            Err(error) => report
                .errors
                .push(format!("{}: {error}", memory.id)),
        }
    }
    Ok(report)
}

fn metadata_map(value: Option<&Value>) -> Map<String, Value> {
    value
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

pub fn summary_value(report: &ImportReport) -> Value {
    serde_json::to_value(report).unwrap_or_else(|_| json!({}))
}
