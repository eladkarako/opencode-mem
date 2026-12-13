//! Maintenance commands: shard validation, embedding migration, warmup.

use crate::embedding::EmbedTask;
use crate::store::{Store, format_tags_for_embedding, now_ms};
use anyhow::Result;
use rayon::prelude::*;
use serde::Serialize;

/// One row prepared by the parallel re-embedding pass: the source shard and
/// display text plus the new content/tag vectors. Kept as an alias so the
/// parallel collection does not spell out the nested generics inline.
type PendingReembed = Result<(
    crate::store::Shard,
    String,
    Vec<f32>,
    Option<Vec<f32>>,
)>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrateReport {
    pub shards_scanned: usize,
    pub rows_scanned: usize,
    pub vectors_rewritten: usize,
    pub shards_updated: usize,
    pub sessions_backfilled: usize,
    pub reembedded: bool,
    pub errors: Vec<String>,
}

pub fn migrate(
    store: &Store,
    reembed: bool,
) -> Result<MigrateReport> {
    if reembed {
        store.embedder.warmup()?;
    }
    let shards = store.list_shards(None, None)?;
    let mut report = MigrateReport {
        shards_scanned: shards.len(),
        rows_scanned: 0,
        vectors_rewritten: 0,
        shards_updated: 0,
        sessions_backfilled: 0,
        reembedded: reembed,
        errors: Vec::new(),
    };

    let mut counted_rows = 0usize;
    for shard in &shards {
        let conn = match store.open_shard(&shard.db_path) {
            Ok(conn) => conn,
            Err(error) => {
                report.errors.push(format!(
                    "{}: {error}",
                    shard.db_path.display()
                ));
                continue;
            }
        };
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM memories", [], |row| {
                row.get(0)
            })
            .unwrap_or(0);
        counted_rows += count.max(0) as usize;
        if store
            .update_shard_count(shard.id, count)
            .is_ok()
        {
            report.shards_updated += 1;
        }

        // Older stores kept the session id only inside metadata JSON.
        let pending: Vec<(String, String)> = {
            let Ok(mut statement) =
                conn.prepare("SELECT id, metadata FROM memories WHERE session_id IS NULL AND metadata IS NOT NULL")
            else {
                continue;
            };
            let Ok(rows) = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                ))
            }) else {
                continue;
            };
            rows.filter_map(|row| row.ok())
                .filter_map(|(id, metadata)| {
                    let value: serde_json::Value =
                        serde_json::from_str(&metadata).ok()?;
                    let session = value
                        .get("sessionID")
                        .or_else(|| value.get("sessionId"))
                        .and_then(|value| value.as_str())
                        .filter(|value| !value.trim().is_empty())?;
                    Some((id, session.to_string()))
                })
                .collect()
        };
        for (id, session) in pending {
            match conn.execute(
                "UPDATE memories SET session_id=?1 WHERE id=?2",
                rusqlite::params![session, id],
            ) {
                Ok(changed) if changed > 0 => {
                    report.sessions_backfilled += 1
                }
                Ok(_) => {}
                Err(error) => report
                    .errors
                    .push(format!("{id}: {error}")),
            }
        }
    }
    report.rows_scanned = counted_rows;

    if reembed {
        let rows = store.load_all("all-projects", "", true)?;
        report.rows_scanned = rows.len();
        // Compute embeddings in parallel, then write sequentially.
        let computed: Vec<PendingReembed> = rows
            .par_iter()
            .map(|found| {
                let vector = store.embedder.embed(
                    &found.row.content,
                    EmbedTask::Document,
                )?;
                let tags = found
                    .row
                    .tags
                    .as_deref()
                    .map(|text| {
                        text.split(',')
                            .map(|tag| tag.trim().to_string())
                            .filter(|tag| !tag.is_empty())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let tags_vector = if tags.is_empty() {
                    None
                } else {
                    Some(store.embedder.embed(
                        &format_tags_for_embedding(&tags),
                        EmbedTask::Document,
                    )?)
                };
                Ok((
                    found.shard.clone(),
                    found.row.id.clone(),
                    vector,
                    tags_vector,
                ))
            })
            .collect();
        for item in computed {
            match item {
                Ok((shard, id, vector, tags_vector)) => {
                    match store.replace_vectors_in_shard(
                        &shard,
                        &id,
                        vector,
                        tags_vector,
                    ) {
                        Ok(true) => report.vectors_rewritten += 1,
                        Ok(false) => {}
                        Err(error) => report
                            .errors
                            .push(format!("{id}: {error}")),
                    }
                }
                Err(error) => report.errors.push(error.to_string()),
            }
        }
    }

    if reembed && report.vectors_rewritten > 0 {
        // Refresh counts after rewrites (row counts do not change, but keeps the
        // metadata table honest if a shard was copied in mid-run).
        for shard in &shards {
            if let Ok(conn) = store.open_shard(&shard.db_path)
                && let Ok(count) = conn.query_row(
                    "SELECT COUNT(*) FROM memories",
                    [],
                    |row| row.get::<_, i64>(0),
                )
            {
                let _ = store.update_shard_count(shard.id, count);
            }
        }
    }

    let _ = now_ms();
    Ok(report)
}

pub fn shards(store: &Store) -> Result<crate::store::StoreStats> {
    store.stats()
}

pub fn warmup(store: &Store) -> Result<()> {
    store.embedder.warmup()
}
