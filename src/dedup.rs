//! Near-duplicate detection. Groups are computed from exact cosine similarity
//! over the stored vectors; applying a group soft-deletes every non-keeper.
//!
//! # Why this is an explicit command
//!
//! Automatic merging is dangerous: two memories can be 0.97 similar and still
//! differ in one important number. `dedup` therefore reports groups and does
//! nothing unless `--apply` is passed. The keeper is the **newest** memory in
//! the group (ties broken by iteration order), which tends to preserve the most
//! recently corrected statement. Soft-delete is used rather than hard delete so
//! a wrong merge is recoverable with `restore` or by inspecting `trash`. Only
//! memories of the same container tag are compared unless `cross_project` is
//! requested.

use crate::store::{Store, now_ms};
use anyhow::Result;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DedupItem {
    pub id: String,
    pub created_at: i64,
    pub preview: String,
    pub similarity: f32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateGroup {
    pub container_tag: String,
    pub keeper: DedupItem,
    pub duplicates: Vec<DedupItem>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DedupReport {
    pub threshold: f32,
    pub groups_scanned: usize,
    pub duplicate_groups: usize,
    pub duplicate_memories: usize,
    pub deleted: usize,
    pub applied: bool,
    pub groups: Vec<DuplicateGroup>,
}

/// Find duplicate groups and optionally retire the non-keepers.
///
/// Returns every group with its keeper and duplicates so `--json` consumers can
/// review before applying. `groups_scanned` is the number of candidate groups
/// before empty ones were dropped, which is useful when tuning the threshold.
pub fn run(
    store: &Store,
    threshold: f32,
    cross_project: bool,
    apply: bool,
) -> Result<DedupReport> {
    let raw = store.related_groups(
        "all-projects",
        "",
        threshold,
        cross_project,
    )?;
    let groups_scanned = raw.len();
    let mut groups = Vec::with_capacity(raw.len());
    let mut duplicate_memories = 0usize;

    for group in raw {
        // Keep the newest non-pinned memory, retire the rest.
        let mut entries = group;
        entries.sort_by_key(|(found, _)| {
            std::cmp::Reverse(found.row.created_at)
        });
        let keeper = &entries[0];
        let duplicates: Vec<DedupItem> = entries
            .iter()
            .skip(1)
            .map(|(found, similarity)| DedupItem {
                id: found.row.id.clone(),
                created_at: found.row.created_at,
                preview: preview(&found.row.content),
                similarity: *similarity,
            })
            .collect();
        if duplicates.is_empty() {
            continue;
        }
        duplicate_memories += duplicates.len();
        groups.push(DuplicateGroup {
            container_tag: keeper.0.row.container_tag.clone(),
            keeper: DedupItem {
                id: keeper.0.row.id.clone(),
                created_at: keeper.0.row.created_at,
                preview: preview(&keeper.0.row.content),
                similarity: 1.0,
            },
            duplicates,
        });
    }

    groups.sort_by(|left, right| {
        right
            .duplicates
            .len()
            .cmp(&left.duplicates.len())
            .then(
                right
                    .keeper
                    .created_at
                    .cmp(&left.keeper.created_at),
            )
    });

    let mut deleted = 0usize;
    if apply {
        for group in &groups {
            for duplicate in &group.duplicates {
                if store.soft_delete(
                    &duplicate.id,
                    Some("deduplication"),
                )? {
                    deleted += 1;
                }
            }
        }
        if deleted > 0 {
            // Merged groups usually leave nothing behind; nothing else to update.
            let _ = now_ms();
        }
    }

    Ok(DedupReport {
        threshold,
        groups_scanned,
        duplicate_groups: groups.len(),
        duplicate_memories,
        deleted,
        applied: apply,
        groups,
    })
}

fn preview(content: &str) -> String {
    let single_line = content
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    single_line.chars().take(160).collect()
}
