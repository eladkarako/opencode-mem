use super::*;
use crate::privacy::{
    is_fully_private, sanitize_json_value, sanitize_memory_content,
};
use crate::tags::{Scope, parse_container_tag, sanitize_tags};
use anyhow::Result;
use rayon::prelude::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Default, Clone)]
pub struct AddMemoryInput {
    pub id: Option<String>,
    pub content: String,
    pub container_tag: String,
    pub memory_type: Option<String>,
    pub tags: Vec<String>,
    pub source: Option<String>,
    pub session_id: Option<String>,
    pub prompt_id: Option<String>,
    pub metadata: Map<String, Value>,
    pub pinned: bool,
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
    pub display_name: Option<String>,
    pub user_name: Option<String>,
    pub user_email: Option<String>,
    pub project_path: Option<String>,
    pub project_name: Option<String>,
    pub git_repo_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AddOutcome {
    pub id: String,
    pub created: bool,
}

/// Field bundle for [`Store::update_memory`]. Bundling keeps the two update
/// entry points (markdown-aware and index-only) from drifting apart.
struct MemoryUpdate {
    content: Option<String>,
    tags: Option<Vec<String>>,
    memory_type: Option<String>,
    metadata_patch: Option<Map<String, Value>>,
    pinned: Option<bool>,
    write_markdown: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub id: String,
    pub memory: String,
    pub similarity: f32,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
    pub container_tag: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_repo_url: Option<String>,
    pub is_pinned: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListRow {
    pub id: String,
    pub summary: String,
    pub created_at: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub memory_type: Option<String>,
    pub tags: Vec<String>,
    pub metadata: Option<Value>,
    pub session_id: Option<String>,
    pub display_name: Option<String>,
    pub project_path: Option<String>,
    pub project_name: Option<String>,
    pub is_pinned: bool,
    pub deleted_at: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct ListFilters {
    pub memory_type: Option<String>,
    pub tags: Vec<String>,
    pub include_deleted: bool,
    pub offset: usize,
}

#[derive(Debug, Clone)]
pub struct SearchQuery {
    pub query_vector: Vec<f32>,
    pub query_text: String,
    pub scope: String,
    pub container_tag: String,
    pub limit: usize,
    pub threshold: f32,
    pub exclude_session: Option<String>,
    pub max_age_days: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShardStats {
    pub scope: String,
    pub scope_hash: String,
    pub shard_index: i64,
    pub path: String,
    pub total: i64,
    pub active: i64,
    pub trash: i64,
    pub pinned: i64,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StoreStats {
    pub shards: Vec<ShardStats>,
    pub total: i64,
    pub active: i64,
    pub trash: i64,
    pub pinned: i64,
    pub projects: usize,
    pub users: usize,
}

fn metadata_json(
    input: &AddMemoryInput,
    markdown_rel_path: Option<&str>,
) -> Option<String> {
    let mut map = input.metadata.clone();
    if let Some(source) = &input.source {
        map.entry("source")
            .or_insert_with(|| json!(source));
    }
    if let Some(session) = &input.session_id {
        map.entry("sessionID")
            .or_insert_with(|| json!(session));
    }
    if let Some(prompt) = &input.prompt_id {
        map.entry("promptId")
            .or_insert_with(|| json!(prompt));
    }
    if input.source.as_deref() == Some("auto-capture") {
        map.entry("captureTimestamp")
            .or_insert_with(|| json!(now_ms()));
    }
    if let Some(rel_path) = markdown_rel_path {
        map.entry("markdownRelPath".to_string())
            .or_insert_with(|| json!(rel_path));
    }
    if map.is_empty() {
        None
    } else {
        Some(sanitize_json_value(&Value::Object(map)).to_string())
    }
}

impl Store {
    pub fn add_memory(
        &self,
        input: AddMemoryInput,
    ) -> Result<AddOutcome> {
        self.add_memory_impl(input, true)
    }

    /// Index an existing Markdown file without writing a second copy back out.
    pub fn add_memory_index_only(
        &self,
        input: AddMemoryInput,
    ) -> Result<AddOutcome> {
        self.add_memory_impl(input, false)
    }

    fn add_memory_impl(
        &self,
        mut input: AddMemoryInput,
        write_markdown: bool,
    ) -> Result<AddOutcome> {
        input.content =
            sanitize_memory_content(input.content.trim());
        if input.content.trim().is_empty() {
            return crate::error::bail_validation(
                "memory content is empty after redaction",
            );
        }
        if is_fully_private(&input.content) {
            return crate::error::bail_privacy(
                "memory content is entirely private",
            );
        }
        input.tags = sanitize_tags(&input.tags);
        input.memory_type = input
            .memory_type
            .map(|value| sanitize_memory_content(&value));
        let (scope, hash) = parse_container_tag(
            &input.container_tag,
        )
        .ok_or_else(|| {
            anyhow::anyhow!(
                "invalid container tag: {}",
                input.container_tag
            )
        })?;

        let replay_id =
            if input.source.as_deref() == Some("auto-capture") {
                input.prompt_id.as_ref().map(|prompt| {
                    let material = serde_json::to_string(&(
                        &input.container_tag,
                        prompt,
                    ))
                    .unwrap_or_default();
                    format!(
                        "mem_capture_{}",
                        crate::config::hash16(material.as_bytes())
                    )
                })
            } else {
                None
            };
        if let Some(id) = &replay_id
            && let Some(found) = self.find_by_id(id)?
        {
            return Ok(AddOutcome {
                id: found.row.id,
                created: false,
            });
        }

        let content_for_embedding = input.content.clone();
        let tags_for_embedding = input.tags.clone();
        let (vector, tags_vector) = rayon::join(
            || {
                self.embedder.embed(
                    &content_for_embedding,
                    crate::embedding::EmbedTask::Document,
                )
            },
            || {
                if tags_for_embedding.is_empty() {
                    Ok(None)
                } else {
                    self.embedder
                        .embed(
                            &format_tags_for_embedding(
                                &tags_for_embedding,
                            ),
                            crate::embedding::EmbedTask::Document,
                        )
                        .map(Some)
                }
            },
        );
        let vector = vector?;
        let tags_vector = tags_vector?;

        let id = replay_id
            .or_else(|| input.id.clone())
            .unwrap_or_else(|| self.new_id());
        let markdown_rel_path = (write_markdown
            && self.config.is_markdown_backend())
        .then(|| {
            self.config
                .paths
                .markdown_file_name(&id)
        });
        let metadata =
            metadata_json(&input, markdown_rel_path.as_deref());
        let now = now_ms();
        let created_at = input.created_at.unwrap_or(now);
        let updated_at = input.updated_at.unwrap_or(created_at);
        let tags_text = if input.tags.is_empty() {
            None
        } else {
            Some(input.tags.join(","))
        };
        let session_id = input.session_id.clone().or_else(|| {
            metadata
                .as_deref()
                .and_then(|text| {
                    serde_json::from_str::<Value>(text).ok()
                })
                .and_then(|value| {
                    value
                        .get("sessionID")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                })
        });

        let record = MemoryRecord {
            id: id.clone(),
            content: input.content.clone(),
            vector,
            tags_vector,
            container_tag: input.container_tag.clone(),
            tags: tags_text,
            memory_type: input.memory_type.clone(),
            created_at,
            updated_at,
            metadata,
            display_name: input.display_name.clone(),
            user_name: input.user_name.clone(),
            user_email: input.user_email.clone(),
            project_path: input.project_path.clone(),
            project_name: input.project_name.clone(),
            git_repo_url: input.git_repo_url.clone(),
            is_pinned: input.pinned,
            session_id,
            deleted_at: None,
        };

        let inserted = self.with_write(|| {
            let shard = self.get_write_shard(scope, &hash)?;
            let conn = self.open_shard(&shard.db_path)?;
            let changed = insert_record(&conn, &record)?;
            if changed {
                let count: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM memories",
                    [],
                    |row| row.get(0),
                )?;
                self.update_shard_count(shard.id, count)?;
            }
            Ok(changed)
        })?;

        if inserted
            && write_markdown
            && self.config.is_markdown_backend()
            && let Err(error) = crate::markdown::write_memory_file(
                &self.config,
                &record,
            )
        {
            eprintln!("warning: markdown write failed: {error}");
        }

        Ok(AddOutcome {
            id,
            created: inserted,
        })
    }

    pub fn update_memory(
        &self,
        id: &str,
        content: Option<String>,
        tags: Option<Vec<String>>,
        memory_type: Option<String>,
        metadata_patch: Option<Map<String, Value>>,
        pinned: Option<bool>,
    ) -> Result<Option<MemoryRecord>> {
        self.update_memory_impl(
            id,
            MemoryUpdate {
                content,
                tags,
                memory_type,
                metadata_patch,
                pinned,
                write_markdown: true,
            },
        )
    }

    pub fn update_memory_index_only(
        &self,
        id: &str,
        content: Option<String>,
        tags: Option<Vec<String>>,
        memory_type: Option<String>,
        metadata_patch: Option<Map<String, Value>>,
        pinned: Option<bool>,
    ) -> Result<Option<MemoryRecord>> {
        self.update_memory_impl(
            id,
            MemoryUpdate {
                content,
                tags,
                memory_type,
                metadata_patch,
                pinned,
                write_markdown: false,
            },
        )
    }

    /// Shared implementation for [`Store::update_memory`] and
    /// [`Store::update_memory_index_only`]. `write_markdown` is the only
    /// difference: markdown reindexing passes `false` because the file on disk
    /// is already the source of truth.
    fn update_memory_impl(
        &self,
        id: &str,
        update: MemoryUpdate,
    ) -> Result<Option<MemoryRecord>> {
        let MemoryUpdate {
            content,
            tags,
            memory_type,
            metadata_patch,
            pinned,
            write_markdown,
        } = update;
        let Some(found) = self.find_by_id(id)? else {
            return Ok(None);
        };
        let old = found.row;
        let new_content = match content {
            Some(value) => {
                let sanitized =
                    sanitize_memory_content(value.trim());
                if sanitized.trim().is_empty()
                    || is_fully_private(&sanitized)
                {
                    return crate::error::bail_privacy(
                        "refusing to store empty or fully private memory content",
                    );
                }
                sanitized
            }
            None => old.content.clone(),
        };
        let new_tags = match tags {
            Some(values) => sanitize_tags(&values),
            None => old
                .tags
                .as_deref()
                .map(|text| {
                    text.split(',')
                        .map(|t| t.trim().to_string())
                        .filter(|t| !t.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
        };
        let new_type = memory_type
            .map(|value| sanitize_memory_content(&value))
            .or_else(|| old.memory_type.clone());

        let content_changed = new_content != old.content;
        let tags_changed = new_tags.join(",")
            != old.tags.clone().unwrap_or_default();
        let (vector, tags_vector) = if content_changed
            || tags_changed
        {
            let tags_for_embedding = new_tags.clone();
            let (vector, tags_vector) = rayon::join(
                || {
                    if content_changed {
                        self.embedder
                            .embed(&new_content, crate::embedding::EmbedTask::Document)
                            .map(Some)
                    } else {
                        Ok(None)
                    }
                },
                || {
                    if tags_changed && !tags_for_embedding.is_empty()
                    {
                        self.embedder
                            .embed(
                                &format_tags_for_embedding(&tags_for_embedding),
                                crate::embedding::EmbedTask::Document,
                            )
                            .map(Some)
                    } else {
                        Ok(None)
                    }
                },
            );
            (
                vector?.or_else(|| Some(old.vector.clone())),
                tags_vector?.or_else(|| old.tags_vector.clone()),
            )
        } else {
            (Some(old.vector.clone()), old.tags_vector.clone())
        };

        let mut metadata = old
            .metadata
            .as_deref()
            .and_then(|text| {
                serde_json::from_str::<Value>(text).ok()
            })
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default();
        if let Some(patch) = metadata_patch {
            for (key, value) in patch {
                metadata.insert(key, sanitize_json_value(&value));
            }
        }
        if write_markdown && self.config.is_markdown_backend() {
            metadata
                .entry("markdownRelPath".to_string())
                .or_insert_with(|| {
                    json!(self.config.paths.markdown_file_name(id))
                });
        }
        let metadata_text = if metadata.is_empty() {
            None
        } else {
            Some(Value::Object(metadata).to_string())
        };
        let now = now_ms();
        let updated = MemoryRecord {
            id: old.id.clone(),
            content: new_content,
            vector: vector.unwrap_or_default(),
            tags_vector,
            container_tag: old.container_tag.clone(),
            tags: if new_tags.is_empty() {
                None
            } else {
                Some(new_tags.join(","))
            },
            memory_type: new_type,
            created_at: old.created_at,
            updated_at: now,
            metadata: metadata_text,
            display_name: old.display_name.clone(),
            user_name: old.user_name.clone(),
            user_email: old.user_email.clone(),
            project_path: old.project_path.clone(),
            project_name: old.project_name.clone(),
            git_repo_url: old.git_repo_url.clone(),
            is_pinned: pinned.unwrap_or(old.is_pinned),
            session_id: old.session_id.clone(),
            deleted_at: old.deleted_at,
        };

        self.with_write(|| {
            let conn = self.open_shard(&found.shard.db_path)?;
            conn.execute(
                "UPDATE memories SET content=?1, vector=?2, tags_vector=?3, tags=?4, type=?5,
                    updated_at=?6, metadata=?7, is_pinned=?8 WHERE id=?9",
                params![
                    updated.content,
                    vec_to_blob(&updated.vector),
                    updated.tags_vector.as_ref().map(|v| vec_to_blob(v)),
                    updated.tags,
                    updated.memory_type,
                    updated.updated_at,
                    updated.metadata,
                    if updated.is_pinned { 1 } else { 0 },
                    updated.id
                ],
            )?;
            Ok(())
        })?;

        if write_markdown
            && self.config.is_markdown_backend()
            && let Err(error) = crate::markdown::write_memory_file(
                &self.config,
                &updated,
            )
        {
            eprintln!("warning: markdown write failed: {error}");
        }
        Ok(Some(updated))
    }

    pub fn soft_delete(
        &self,
        id: &str,
        reason: Option<&str>,
    ) -> Result<bool> {
        let Some(found) = self.find_by_id(id)? else {
            return Ok(false);
        };
        let mut metadata = found
            .row
            .metadata
            .as_deref()
            .and_then(|text| {
                serde_json::from_str::<Value>(text).ok()
            })
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default();
        if let Some(reason) = reason {
            metadata.insert(
                "deletedReason".into(),
                json!(sanitize_memory_content(reason)),
            );
        }
        let now = now_ms();
        self.with_write(|| {
            let conn = self.open_shard(&found.shard.db_path)?;
            conn.execute(
                "UPDATE memories SET deleted_at=?1, updated_at=?1, metadata=?2 WHERE id=?3",
                params![now, Value::Object(metadata).to_string(), id],
            )?;
            Ok(())
        })?;
        if self.config.is_markdown_backend()
            && let Err(error) = crate::markdown::remove_memory_file(
                &self.config,
                found.row.metadata.as_deref(),
            )
        {
            eprintln!("warning: markdown remove failed: {error}");
        }
        Ok(true)
    }

    pub fn restore(
        &self,
        id: &str,
    ) -> Result<bool> {
        let Some(found) = self.find_by_id(id)? else {
            return Ok(false);
        };
        self.with_write(|| {
            let conn = self.open_shard(&found.shard.db_path)?;
            conn.execute(
                "UPDATE memories SET deleted_at=NULL WHERE id=?1",
                params![id],
            )?;
            Ok(())
        })?;
        if self.config.is_markdown_backend()
            && let Err(error) = crate::markdown::write_memory_file(
                &self.config,
                &found.row,
            )
        {
            eprintln!("warning: markdown restore failed: {error}");
        }
        Ok(true)
    }

    pub fn hard_delete(
        &self,
        id: &str,
    ) -> Result<bool> {
        let Some(found) = self.find_by_id(id)? else {
            return Ok(false);
        };
        self.with_write(|| {
            let conn = self.open_shard(&found.shard.db_path)?;
            conn.execute(
                "DELETE FROM memories WHERE id=?1",
                params![id],
            )?;
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM memories",
                [],
                |row| row.get(0),
            )?;
            self.update_shard_count(found.shard.id, count)?;
            Ok(())
        })?;
        if self.config.is_markdown_backend()
            && let Err(error) = crate::markdown::remove_memory_file(
                &self.config,
                found.row.metadata.as_deref(),
            )
        {
            eprintln!("warning: markdown remove failed: {error}");
        }
        Ok(true)
    }

    pub fn purge_trash(
        &self,
        cutoff_ms: i64,
    ) -> Result<usize> {
        let shards = self.list_shards(None, None)?;
        let mut deleted = 0usize;
        for shard in shards {
            let removed = self.with_write(|| {
                let conn = self.open_shard(&shard.db_path)?;
                let count = conn.execute(
                    "DELETE FROM memories WHERE deleted_at IS NOT NULL AND deleted_at < ?1",
                    params![cutoff_ms],
                )?;
                let total: i64 =
                    conn.query_row("SELECT COUNT(*) FROM memories", [], |row| row.get(0))?;
                self.update_shard_count(shard.id, total)?;
                Ok(count)
            })?;
            deleted += removed;
        }
        Ok(deleted)
    }

    pub fn set_pinned(
        &self,
        id: &str,
        pinned: bool,
    ) -> Result<bool> {
        let Some(found) = self.find_by_id(id)? else {
            return Ok(false);
        };
        self.with_write(|| {
            let conn = self.open_shard(&found.shard.db_path)?;
            conn.execute(
                "UPDATE memories SET is_pinned=?1 WHERE id=?2",
                params![if pinned { 1 } else { 0 }, id],
            )?;
            Ok(())
        })?;
        Ok(true)
    }

    /// Hybrid search across the shards selected by `query.scope`.
    ///
    /// Shards are scanned in parallel (`rayon`), each returning its own top
    /// `limit`, and the merged list is re-sorted and truncated. Scanning every
    /// shard would be simpler but would make `all-projects` on a large store
    /// noticeably slower, and the extra candidates would almost never survive
    /// the global truncation.
    ///
    /// The score is a blend, not pure cosine:
    ///
    /// ```text
    /// base         = 0.6 * content_similarity + 0.4 * max(tag_similarity, tag_boost)
    /// hybrid       = max(base, 0.5 * content + 0.3 * tags + 0.2 * keyword)
    /// ```
    ///
    /// The `max` matters: when the query has no usable tokens the keyword term
    /// is zero, so the hybrid formula would *punish* every result. Taking the
    /// maximum keeps lexical matching a bonus instead of a requirement.
    ///
    /// Deleted rows are excluded in SQL; `max_age_days` and `exclude_session`
    /// are applied per row. A threshold of `0.6` is the historical default.
    pub fn search(
        &self,
        query: &SearchQuery,
    ) -> Result<Vec<SearchResult>> {
        let shards =
            self.resolve_shards(&query.scope, &query.container_tag)?;
        if shards.is_empty() {
            return Ok(Vec::new());
        }
        let cutoff = query
            .max_age_days
            .map(|days| now_ms() - days as i64 * 86_400_000);
        let per_shard: Vec<Result<Vec<SearchResult>>> = shards
            .par_iter()
            .map(|shard| {
                self.search_shard(
                    shard,
                    &query.query_vector,
                    &query.query_text,
                    if query.scope == "all-projects" {
                        ""
                    } else {
                        &query.container_tag
                    },
                    query.limit,
                    query.threshold,
                    query.exclude_session.as_deref(),
                    cutoff,
                )
            })
            .collect();

        let mut merged: Vec<SearchResult> = Vec::new();
        for chunk in per_shard {
            merged.extend(chunk?);
        }
        merged.sort_by(|left, right| {
            right
                .similarity
                .partial_cmp(&left.similarity)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        merged.truncate(query.limit.max(1));
        Ok(merged)
    }

    /// Score one shard. All rows are loaded first because the query vector must
    /// be compared in Rust, then scored in parallel.
    ///
    /// `container_tag` empty means "whole shard" (used by `all-projects`, where
    /// one shard may hold several projects); otherwise the SQL filter narrows to
    /// one project before any vector work happens.
    #[allow(clippy::too_many_arguments)]
    fn search_shard(
        &self,
        shard: &Shard,
        query_vector: &[f32],
        query_text: &str,
        container_tag: &str,
        limit: usize,
        threshold: f32,
        exclude_session: Option<&str>,
        cutoff_ms: Option<i64>,
    ) -> Result<Vec<SearchResult>> {
        let conn = self.open_shard(&shard.db_path)?;
        let sql = if container_tag.is_empty() {
            "SELECT id, content, vector, tags_vector, container_tag, tags, type, created_at, updated_at,
                    metadata, display_name, user_name, user_email, project_path, project_name,
                    git_repo_url, is_pinned, session_id, deleted_at
             FROM memories WHERE deleted_at IS NULL"
        } else {
            "SELECT id, content, vector, tags_vector, container_tag, tags, type, created_at, updated_at,
                    metadata, display_name, user_name, user_email, project_path, project_name,
                    git_repo_url, is_pinned, session_id, deleted_at
             FROM memories WHERE deleted_at IS NULL AND container_tag=?1"
        };
        let mut statement = conn.prepare(sql)?;
        let mut rows: Vec<MemoryRecord> = Vec::new();
        if container_tag.is_empty() {
            let mut query = statement.query([])?;
            while let Some(row) = query.next()? {
                rows.push(row_to_memory(row)?);
            }
        } else {
            let mut query =
                statement.query(params![container_tag])?;
            while let Some(row) = query.next()? {
                rows.push(row_to_memory(row)?);
            }
        }

        let tokens = tokenize_query_text(query_text);
        let mut results: Vec<SearchResult> = rows
            .par_iter()
            .filter_map(|row| {
                if let Some(session) = exclude_session
                    && row.session_id.as_deref() == Some(session)
                {
                    return None;
                }
                if let Some(cutoff) = cutoff_ms
                    && row.created_at < cutoff
                {
                    return None;
                }
                let content_similarity =
                    cosine_similarity(query_vector, &row.vector);
                let tags = row
                    .tags
                    .as_deref()
                    .map(normalize_tags)
                    .unwrap_or_default();
                let tags_similarity = row
                    .tags_vector
                    .as_ref()
                    .map(|vector| {
                        cosine_similarity(query_vector, vector)
                    })
                    .unwrap_or(0.0);
                let boost = exact_tag_boost(&tokens, &tags);
                let final_tags = tags_similarity.max(boost);
                let vector_similarity =
                    content_similarity * 0.6 + final_tags * 0.4;
                let keyword = if tokens.is_empty() {
                    0.0
                } else {
                    keyword_score(
                        &tokens,
                        &row.content.to_lowercase(),
                        &tags,
                    )
                };
                let similarity = if tokens.is_empty() {
                    vector_similarity
                } else {
                    vector_similarity.max(
                        content_similarity * 0.5
                            + final_tags * 0.3
                            + keyword * 0.2,
                    )
                };
                if !similarity.is_finite() || similarity < threshold
                {
                    return None;
                }
                Some(SearchResult {
                    id: row.id.clone(),
                    memory: row.content.clone(),
                    similarity,
                    created_at: row.created_at,
                    tags: row
                        .tags
                        .as_deref()
                        .map(|text| {
                            text.split(',')
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default(),
                    metadata: row.metadata.as_deref().and_then(
                        |text| serde_json::from_str(text).ok(),
                    ),
                    container_tag: row.container_tag.clone(),
                    session_id: row.session_id.clone(),
                    display_name: row.display_name.clone(),
                    user_name: row.user_name.clone(),
                    user_email: row.user_email.clone(),
                    project_path: row.project_path.clone(),
                    project_name: row.project_name.clone(),
                    git_repo_url: row.git_repo_url.clone(),
                    is_pinned: row.is_pinned,
                })
            })
            .collect();
        results.sort_by(|left, right| {
            right
                .similarity
                .partial_cmp(&left.similarity)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        results.truncate(limit.max(1));
        Ok(results)
    }

    pub fn resolve_shards(
        &self,
        scope: &str,
        container_tag: &str,
    ) -> Result<Vec<Shard>> {
        if scope == "all-projects" {
            let mut shards =
                self.list_shards(Some(Scope::User), None)?;
            shards.extend(
                self.list_shards(Some(Scope::Project), None)?,
            );
            Ok(shards)
        } else {
            let (scope, hash) = parse_container_tag(container_tag)
                .ok_or_else(|| {
                anyhow::anyhow!(
                    "invalid container tag: {container_tag}"
                )
            })?;
            self.list_shards(Some(scope), Some(&hash))
        }
    }

    pub fn list_memories(
        &self,
        scope: &str,
        container_tag: &str,
        limit: usize,
        filters: &ListFilters,
    ) -> Result<Vec<ListRow>> {
        let shards = self.resolve_shards(scope, container_tag)?;
        if shards.is_empty() {
            return Ok(Vec::new());
        }
        let tag = if scope == "all-projects" {
            ""
        } else {
            container_tag
        };
        let per_shard: Vec<Result<Vec<MemoryRecord>>> = shards
            .par_iter()
            .map(|shard| self.load_shard_rows(shard, tag, filters))
            .collect();
        let mut rows: Vec<MemoryRecord> = Vec::new();
        for chunk in per_shard {
            rows.extend(chunk?);
        }
        dedup_by_id(&mut rows);
        rows.sort_by(|left, right| {
            right
                .is_pinned
                .cmp(&left.is_pinned)
                .then(right.created_at.cmp(&left.created_at))
        });
        let selected = rows
            .into_iter()
            .skip(filters.offset)
            .take(limit)
            .collect::<Vec<_>>();
        let mut result: Vec<ListRow> = selected
            .into_iter()
            .map(list_row_from_record)
            .collect();
        result
            .sort_by_key(|row| std::cmp::Reverse(row.created_at_ms));
        Ok(result)
    }

    pub fn load_all(
        &self,
        scope: &str,
        container_tag: &str,
        include_deleted: bool,
    ) -> Result<Vec<FoundMemory>> {
        let shards = self.resolve_shards(scope, container_tag)?;
        let tag = if scope == "all-projects" {
            ""
        } else {
            container_tag
        };
        let per_shard: Vec<Result<Vec<FoundMemory>>> = shards
            .par_iter()
            .map(|shard| {
                let conn = self.open_shard(&shard.db_path)?;
                let sql = if include_deleted {
                    "SELECT id, content, vector, tags_vector, container_tag, tags, type, created_at, updated_at,
                            metadata, display_name, user_name, user_email, project_path, project_name,
                            git_repo_url, is_pinned, session_id, deleted_at
                     FROM memories"
                } else {
                    "SELECT id, content, vector, tags_vector, container_tag, tags, type, created_at, updated_at,
                            metadata, display_name, user_name, user_email, project_path, project_name,
                            git_repo_url, is_pinned, session_id, deleted_at
                     FROM memories WHERE deleted_at IS NULL"
                };
                let mut statement = conn.prepare(sql)?;
                let mut query = statement.query([])?;
                let mut rows = Vec::new();
                while let Some(row) = query.next()? {
                    let record = row_to_memory(row)?;
                    if tag.is_empty() || record.container_tag == tag {
                        rows.push(FoundMemory { shard: shard.clone(), row: record });
                    }
                }
                Ok(rows)
            })
            .collect();
        let mut output = Vec::new();
        for chunk in per_shard {
            output.extend(chunk?);
        }
        Ok(output)
    }

    fn load_shard_rows(
        &self,
        shard: &Shard,
        container_tag: &str,
        filters: &ListFilters,
    ) -> Result<Vec<MemoryRecord>> {
        let conn = self.open_shard(&shard.db_path)?;
        let mut clauses = Vec::new();
        if !filters.include_deleted {
            clauses.push("deleted_at IS NULL");
        }
        if !container_tag.is_empty() {
            clauses.push("container_tag = ?");
        }
        if filters.memory_type.is_some() {
            clauses.push("type = ?");
        }
        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", clauses.join(" AND "))
        };
        let sql = format!(
            "SELECT id, content, vector, tags_vector, container_tag, tags, type, created_at, updated_at,
                    metadata, display_name, user_name, user_email, project_path, project_name,
                    git_repo_url, is_pinned, session_id, deleted_at
             FROM memories{where_sql}"
        );
        let mut statement = conn.prepare(&sql)?;
        let mut values: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        if !container_tag.is_empty() {
            values.push(Box::new(container_tag.to_string()));
        }
        if let Some(kind) = &filters.memory_type {
            values.push(Box::new(kind.clone()));
        }
        let params: Vec<&dyn rusqlite::ToSql> = values
            .iter()
            .map(|v| v.as_ref())
            .collect();
        let mut query = statement.query(params.as_slice())?;
        let mut rows = Vec::new();
        while let Some(row) = query.next()? {
            let record = row_to_memory(row)?;
            if !filters.tags.is_empty() {
                let memory_tags = record
                    .tags
                    .as_deref()
                    .map(normalize_tags)
                    .unwrap_or_default();
                if !filters.tags.iter().all(|wanted| {
                    memory_tags
                        .iter()
                        .any(|tag| tag == &wanted.to_lowercase())
                }) {
                    continue;
                }
            }
            rows.push(record);
        }
        Ok(rows)
    }

    pub fn stats(&self) -> Result<StoreStats> {
        let shards = self.list_shards(None, None)?;
        let per_shard: Vec<ShardStats> = shards
            .par_iter()
            .map(|shard| {
                let mut stats = ShardStats {
                    scope: shard.scope.as_str().into(),
                    scope_hash: shard.scope_hash.clone(),
                    shard_index: shard.shard_index,
                    path: shard.db_path.display().to_string(),
                    total: 0,
                    active: 0,
                    trash: 0,
                    pinned: 0,
                };
                if let Ok(conn) = self.open_shard(&shard.db_path)
                    && let Ok(mut statement) = conn.prepare(
                        "SELECT COUNT(*),
                                SUM(CASE WHEN deleted_at IS NULL THEN 1 ELSE 0 END),
                                SUM(CASE WHEN deleted_at IS NOT NULL THEN 1 ELSE 0 END),
                                SUM(CASE WHEN is_pinned=1 AND deleted_at IS NULL THEN 1 ELSE 0 END)
                         FROM memories",
                    )
                    && let Ok(row) = statement.query_row([], |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, Option<i64>>(1)?.unwrap_or(0),
                            row.get::<_, Option<i64>>(2)?.unwrap_or(0),
                            row.get::<_, Option<i64>>(3)?.unwrap_or(0),
                        ))
                    })
                {
                    stats.total = row.0;
                    stats.active = row.1;
                    stats.trash = row.2;
                    stats.pinned = row.3;
                }
                stats
            })
            .collect();

        let mut total = 0;
        let mut active = 0;
        let mut trash = 0;
        let mut pinned = 0;
        let mut projects = HashSet::new();
        let mut users = HashSet::new();
        for stats in &per_shard {
            total += stats.total;
            active += stats.active;
            trash += stats.trash;
            pinned += stats.pinned;
            if stats.scope == "project" {
                projects.insert(stats.scope_hash.clone());
            } else {
                users.insert(stats.scope_hash.clone());
            }
        }
        Ok(StoreStats {
            shards: per_shard,
            total,
            active,
            trash,
            pinned,
            projects: projects.len(),
            users: users.len(),
        })
    }

    pub fn count_scope(
        &self,
        scope: Scope,
        hash: Option<&str>,
    ) -> Result<(i64, i64)> {
        let shards = self.list_shards(Some(scope), hash)?;
        let counts: Vec<(i64, i64)> = shards
            .par_iter()
            .map(|shard| {
                let conn = match self.open_shard(&shard.db_path) {
                    Ok(conn) => conn,
                    Err(_) => return (0, 0),
                };
                conn.query_row(
                    "SELECT SUM(CASE WHEN deleted_at IS NULL THEN 1 ELSE 0 END),
                            SUM(CASE WHEN deleted_at IS NOT NULL THEN 1 ELSE 0 END)
                     FROM memories",
                    [],
                    |row| {
                        Ok((
                            row.get::<_, Option<i64>>(0)?.unwrap_or(0),
                            row.get::<_, Option<i64>>(1)?.unwrap_or(0),
                        ))
                    },
                )
                .unwrap_or((0, 0))
            })
            .collect();
        Ok(counts
            .into_iter()
            .fold((0, 0), |acc, item| {
                (acc.0 + item.0, acc.1 + item.1)
            }))
    }

    /// Count the rows retention cleanup would remove.
    pub fn count_older_than(
        &self,
        cutoff_ms: i64,
        container_filter: Option<&str>,
    ) -> Result<i64> {
        let shards = self.list_shards(None, None)?;
        let per_shard: Vec<i64> = shards
            .par_iter()
            .map(|shard| {
                let conn = match self.open_shard(&shard.db_path) {
                    Ok(conn) => conn,
                    Err(_) => return 0,
                };
                let sql = if container_filter.is_some() {
                    "SELECT COUNT(*) FROM memories
                     WHERE updated_at < ?1 AND is_pinned=0 AND deleted_at IS NULL AND container_tag=?2"
                } else {
                    "SELECT COUNT(*) FROM memories
                     WHERE updated_at < ?1 AND is_pinned=0 AND deleted_at IS NULL"
                };
                let count = if let Some(tag) = container_filter {
                    conn.query_row(sql, params![cutoff_ms, tag], |row| row.get::<_, i64>(0))
                } else {
                    conn.query_row(sql, params![cutoff_ms], |row| row.get::<_, i64>(0))
                };
                count.unwrap_or(0)
            })
            .collect();
        Ok(per_shard.into_iter().sum())
    }

    /// Count trashed rows that are past the retention cutoff.
    pub fn count_trash_older_than(
        &self,
        cutoff_ms: i64,
    ) -> Result<i64> {
        let shards = self.list_shards(None, None)?;
        let per_shard: Vec<i64> = shards
            .par_iter()
            .map(|shard| {
                let conn = match self.open_shard(&shard.db_path) {
                    Ok(conn) => conn,
                    Err(_) => return 0,
                };
                conn.query_row(
                    "SELECT COUNT(*) FROM memories WHERE deleted_at IS NOT NULL AND deleted_at < ?1",
                    params![cutoff_ms],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap_or(0)
            })
            .collect();
        Ok(per_shard.into_iter().sum())
    }

    /// Replace the stored embedding of an existing memory (used by migrate).
    pub fn replace_vectors(
        &self,
        id: &str,
        vector: Vec<f32>,
        tags_vector: Option<Vec<f32>>,
    ) -> Result<bool> {
        let Some(found) = self.find_by_id(id)? else {
            return Ok(false);
        };
        self.replace_vectors_in_shard(
            &found.shard,
            id,
            vector,
            tags_vector,
        )
    }

    pub fn replace_vectors_in_shard(
        &self,
        shard: &Shard,
        id: &str,
        vector: Vec<f32>,
        tags_vector: Option<Vec<f32>>,
    ) -> Result<bool> {
        self.with_write(|| {
            let conn = self.open_shard(&shard.db_path)?;
            let changed = conn.execute(
                "UPDATE memories SET vector=?1, tags_vector=?2 WHERE id=?3",
                params![
                    vec_to_blob(&vector),
                    tags_vector.as_ref().map(|value| vec_to_blob(value)),
                    id
                ],
            )?;
            Ok(changed > 0)
        })
    }

    /// Remove older active memories for retention cleanup. Pinned rows survive.
    pub fn delete_older_than(
        &self,
        cutoff_ms: i64,
        container_filter: Option<&str>,
    ) -> Result<usize> {
        let shards = self.list_shards(None, None)?;
        let mut deleted = 0usize;
        for shard in shards {
            let count = self.with_write(|| {
                let conn = self.open_shard(&shard.db_path)?;
                let changed = if let Some(tag) = container_filter {
                    conn.execute(
                        "DELETE FROM memories
                         WHERE updated_at < ?1 AND is_pinned=0 AND deleted_at IS NULL AND container_tag=?2",
                        params![cutoff_ms, tag],
                    )?
                } else {
                    conn.execute(
                        "DELETE FROM memories
                         WHERE updated_at < ?1 AND is_pinned=0 AND deleted_at IS NULL",
                        params![cutoff_ms],
                    )?
                };
                let total: i64 = conn.query_row("SELECT COUNT(*) FROM memories", [], |row| row.get(0))?;
                self.update_shard_count(shard.id, total)?;
                Ok(changed)
            })?;
            deleted += count;
        }
        Ok(deleted)
    }

    /// Simple embedding-based clusters for dreaming/dedup.
    ///
    /// This is O(n²) in the number of candidates and is therefore only used by
    /// explicit maintenance commands, never by `search`. Each returned group is
    /// a list of `(memory, similarity)` pairs; the first element is not
    /// guaranteed to be a keeper — callers decide that policy.
    pub fn related_groups(
        &self,
        scope: &str,
        container_tag: &str,
        threshold: f32,
        cross_project: bool,
    ) -> Result<Vec<Vec<(FoundMemory, f32)>>> {
        let mut rows = self.load_all(scope, container_tag, false)?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        if !cross_project {
            // Group inside each container tag; project memories stay project-local.
            rows.sort_by(|left, right| {
                left.row
                    .container_tag
                    .cmp(&right.row.container_tag)
            });
        }
        let mut by_tag: HashMap<String, Vec<FoundMemory>> =
            HashMap::new();
        for found in rows {
            let key = if cross_project {
                String::new()
            } else {
                found.row.container_tag.clone()
            };
            by_tag
                .entry(key)
                .or_default()
                .push(found);
        }
        let groups: Vec<Vec<(FoundMemory, f32)>> = by_tag
            .par_iter()
            .flat_map_iter(|(_, entries)| {
                let mut used = vec![false; entries.len()];
                let mut groups = Vec::new();
                for index in 0..entries.len() {
                    if used[index] || entries[index].row.is_pinned {
                        continue;
                    }
                    used[index] = true;
                    let mut group =
                        vec![(entries[index].clone(), 1.0f32)];
                    for other in index + 1..entries.len() {
                        if used[other]
                            || entries[other].row.is_pinned
                        {
                            continue;
                        }
                        let similarity = cosine_similarity(
                            &entries[index].row.vector,
                            &entries[other].row.vector,
                        );
                        if similarity >= threshold {
                            used[other] = true;
                            group.push((
                                entries[other].clone(),
                                similarity,
                            ));
                        }
                    }
                    if group.len() > 1 {
                        groups.push(group);
                    }
                }
                groups.into_iter()
            })
            .collect();
        Ok(groups)
    }
}

fn insert_record(
    conn: &Connection,
    record: &MemoryRecord,
) -> Result<bool> {
    let changed = conn.execute(
        "INSERT OR IGNORE INTO memories
          (id, content, vector, tags_vector, container_tag, tags, type, created_at, updated_at,
           metadata, display_name, user_name, user_email, project_path, project_name,
           git_repo_url, is_pinned, session_id, deleted_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
        params![
            record.id,
            record.content,
            vec_to_blob(&record.vector),
            record.tags_vector.as_ref().map(|v| vec_to_blob(v)),
            record.container_tag,
            record.tags,
            record.memory_type,
            record.created_at,
            record.updated_at,
            record.metadata,
            record.display_name,
            record.user_name,
            record.user_email,
            record.project_path,
            record.project_name,
            record.git_repo_url,
            if record.is_pinned { 1 } else { 0 },
            record.session_id,
            record.deleted_at,
        ],
    )?;
    Ok(changed > 0)
}

fn list_row_from_record(record: MemoryRecord) -> ListRow {
    ListRow {
        id: record.id,
        summary: record.content,
        created_at: chrono::DateTime::from_timestamp_millis(
            record.created_at,
        )
        .unwrap_or_else(chrono::Utc::now)
        .to_rfc3339(),
        created_at_ms: record.created_at,
        updated_at_ms: record.updated_at,
        memory_type: record.memory_type,
        tags: record
            .tags
            .as_deref()
            .map(|text| {
                text.split(',')
                    .map(|tag| tag.trim().to_string())
                    .filter(|tag| !tag.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
        metadata: record
            .metadata
            .as_deref()
            .and_then(|text| serde_json::from_str(text).ok()),
        session_id: record.session_id,
        display_name: record.display_name,
        project_path: record.project_path,
        project_name: record.project_name,
        is_pinned: record.is_pinned,
        deleted_at: record.deleted_at,
    }
}

fn dedup_by_id(rows: &mut Vec<MemoryRecord>) {
    let mut seen = HashSet::new();
    rows.retain(|row| seen.insert(row.id.clone()));
}

pub fn find_existing_id(
    conn: &Connection,
    id: &str,
) -> Result<bool> {
    let found: Option<String> = conn
        .query_row(
            "SELECT id FROM memories WHERE id=?1 LIMIT 1",
            params![id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}
