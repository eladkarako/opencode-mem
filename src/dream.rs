//! "Dreaming": find clusters of related memories and synthesize a connection
//! memory. Explicit command, dry-run unless `--apply` is passed.
//!
//! # Why dry-run is the default
//!
//! Dreaming writes new memories that no human wrote. Running it by accident
//! would pollute the store with plausible-sounding text, so the default prints
//! the proposals only. With `--apply` the LLM generates the prose; without one,
//! a deterministic `fallback_proposal` summarizes the cluster so the command is
//! still useful offline.
//!
//! Groups come from [`crate::store::Store::related_groups`] (cosine similarity,
//! same as `dedup`), capped at `maxGroupsPerRun`. The created memory gets type
//! `dream` and a tag so it can be reviewed or deleted as a batch.

use crate::config::hash16;
use crate::llm::Llm;
use crate::privacy::sanitize_memory_content;
use crate::store::{AddMemoryInput, Store, now_ms};
use anyhow::Result;
use serde::Serialize;
use serde_json::{Map, Value, json};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DreamItem {
    pub id: String,
    pub preview: String,
    pub similarity: f32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DreamGroupReport {
    pub container_tag: String,
    pub memories: Vec<DreamItem>,
    pub proposal: String,
    pub applied_memory_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DreamReport {
    pub threshold: f32,
    pub groups: usize,
    pub created: usize,
    pub applied: bool,
    pub model: Option<String>,
    pub details: Vec<DreamGroupReport>,
}

/// Run one dreaming pass over the top related groups.
///
/// `max_groups` is clamped to at least one so `--max-groups 0` still does
/// something predictable instead of silently doing nothing.
pub fn run(
    store: &Store,
    threshold: f32,
    max_groups: usize,
    cross_project: bool,
    apply: bool,
) -> Result<DreamReport> {
    let raw = store.related_groups(
        "all-projects",
        "",
        threshold,
        cross_project,
    )?;
    let selected: Vec<_> = raw
        .into_iter()
        .take(max_groups.max(1))
        .collect();
    let llm = if apply {
        Llm::from_config(&store.config)?
    } else {
        None
    };
    let mut details = Vec::with_capacity(selected.len());
    let mut created = 0usize;

    for group in selected {
        let entries = group;
        let container_tag = entries[0].0.row.container_tag.clone();
        let memories: Vec<DreamItem> = entries
            .iter()
            .map(|(found, similarity)| DreamItem {
                id: found.row.id.clone(),
                preview: preview(&found.row.content),
                similarity: *similarity,
            })
            .collect();
        let joined = entries
            .iter()
            .map(|(found, _)| {
                format!("- {}", found.row.content.trim())
            })
            .collect::<Vec<_>>()
            .join("\n");
        let proposal = if let Some(llm) = &llm {
            let system = "You synthesize durable knowledge for an AI coding agent. Given related \
                memories, write one compact insight that connects them and is useful later. Do not \
                invent facts, do not repeat the inputs verbatim, and do not claim unverified \
                outcomes. Return plain text only.";
            match llm.complete_text(
                system,
                &format!("Related memories:\n{joined}"),
            ) {
                Ok(text) if !text.trim().is_empty() => {
                    sanitize_memory_content(
                        text.trim()
                            .chars()
                            .take(4000)
                            .collect::<String>()
                            .as_str(),
                    )
                }
                Ok(_) => fallback_proposal(&joined),
                Err(error) => {
                    eprintln!(
                        "warning: dream LLM call failed, using extractive proposal: {error}"
                    );
                    fallback_proposal(&joined)
                }
            }
        } else {
            fallback_proposal(&joined)
        };

        let mut applied_memory_id = None;
        if apply {
            let mut ids: Vec<String> = memories
                .iter()
                .map(|item| item.id.clone())
                .collect();
            ids.sort();
            let id = format!(
                "mem_dream_{}",
                hash16(ids.join("|").as_bytes())
            );
            let mut metadata = Map::new();
            metadata.insert("source".into(), json!("dream"));
            metadata.insert("dreamGroup".into(), json!(ids));
            metadata
                .insert("dreamThreshold".into(), json!(threshold));
            metadata
                .insert("dreamTimestamp".into(), json!(now_ms()));
            let outcome = store.add_memory(AddMemoryInput {
                id: Some(id.clone()),
                content: proposal.clone(),
                container_tag: container_tag.clone(),
                memory_type: Some("connection".into()),
                tags: vec!["dream".into(), "connection".into()],
                source: Some("dream".into()),
                metadata,
                display_name: Some("Dream connection".into()),
                ..Default::default()
            })?;
            if outcome.created {
                created += 1;
            }
            applied_memory_id = Some(outcome.id);
        }

        details.push(DreamGroupReport {
            container_tag,
            memories,
            proposal,
            applied_memory_id,
        });
    }

    Ok(DreamReport {
        threshold,
        groups: details.len(),
        created,
        applied: apply,
        model: llm
            .as_ref()
            .map(|llm| llm.model().to_string()),
        details,
    })
}

fn fallback_proposal(joined: &str) -> String {
    format!("Related memories:\n{joined}")
}

fn preview(content: &str) -> String {
    content
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
        .collect()
}

pub fn proposal_value(report: &DreamReport) -> Value {
    serde_json::to_value(report).unwrap_or(Value::Null)
}
