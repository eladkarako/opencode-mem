//! Retention cleanup: optional age-based deletion of active memories plus
//! permanent purge of old trash entries. Dry-run by default.

use crate::store::{Store, now_ms};
use anyhow::Result;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupReport {
    pub retention_days: u64,
    pub purge_trash_days: u64,
    pub cutoff: i64,
    pub trash_cutoff: i64,
    pub expired_memories: i64,
    pub deleted_memories: i64,
    pub expired_trash: i64,
    pub purged_trash: i64,
    pub applied: bool,
}

/// Count (and with `apply`, delete) expired memories and trash.
///
/// Two independent cutoffs are used so "expire old memories" and "forget the
/// trash after N days" can be configured separately. `retentionDays = 0` means
/// "delete everything", which is why the CLI asks for confirmation and the
/// default is a dry run. Milliseconds are used everywhere (`now_ms`) to match
/// the stored timestamps; days are converted with 86 400 000.
pub fn run(
    store: &Store,
    retention_days: u64,
    purge_trash_days: u64,
    apply: bool,
) -> Result<CleanupReport> {
    let now = now_ms();
    let cutoff = now - retention_days as i64 * 86_400_000;
    let trash_cutoff = now - purge_trash_days as i64 * 86_400_000;

    let expired_memories = store.count_older_than(cutoff, None)?;
    let expired_trash =
        store.count_trash_older_than(trash_cutoff)?;

    let (deleted_memories, purged_trash) = if apply {
        (
            store.delete_older_than(cutoff, None)? as i64,
            store.purge_trash(trash_cutoff)? as i64,
        )
    } else {
        (0, 0)
    };

    Ok(CleanupReport {
        retention_days,
        purge_trash_days,
        cutoff,
        trash_cutoff,
        expired_memories,
        deleted_memories,
        expired_trash,
        purged_trash,
        applied: apply,
    })
}
