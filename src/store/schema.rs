//! SQLite schemas and connection setup.
//!
//! Three databases exist per storage root:
//!
//! 1. `metadata.db` — the shard registry (`shards`) plus optional tag labels.
//! 2. one **shard** per scope/hash — the actual `memories` rows and vectors.
//! 3. auxiliary tables (`user_profiles`, `user_prompts`, ...) which live in
//!    `metadata.db` to keep shard files small.
//!
//! # Compatibility
//!
//! The column names, order-independent `CREATE TABLE IF NOT EXISTS` statements
//! and `MEMORY_SCHEMA_VERSION = 3` match the TypeScript build. The Rust reader
//! must never require a column the old writer did not create, and must tolerate
//! missing optional columns in very old shards.
//!
//! # Pragmas
//!
//! `journal_mode = WAL` lets a long read (search) run while a writer flushes.
//! `synchronous = NORMAL` trades an fsync per commit for speed; a crash can lose
//! the last few memories but cannot corrupt the database. `busy_timeout` is 15
//! seconds because the original plugin may hold a write lock while the console
//! starts. `temp_store = MEMORY` keeps dedup sorts out of the temp directory.

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension};
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

/// Schema version written into `shard_metadata.schema_version`.
///
/// Bumping this is a breaking change for older builds; migrations must stay
/// additive.
pub const MEMORY_SCHEMA_VERSION: i64 = 3;

/// Open a SQLite database with the pragmas the rest of the store relies on.
///
/// Parent directories are created, the connection uses WAL, and pragma failures
/// are intentionally ignored (`.ok()`): an exotic filesystem may reject WAL,
/// and the database still works in rollback-journal mode.
pub fn open_connection(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let conn = Connection::open(path).with_context(|| {
        format!("open SQLite database {}", path.display())
    })?;
    conn.busy_timeout(Duration::from_secs(15))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA temp_store = MEMORY;",
    )
    .ok();
    Ok(conn)
}

/// Create the shard tables and indexes if they do not exist.
///
/// The `memories.vector` column is a raw little-endian `f32` BLOB (see
/// [`crate::store::vectors`]); SQLite never inspects it, which is why vector
/// search happens in Rust over a full scan instead of SQL.
pub fn init_shard(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS shard_metadata (
          key TEXT PRIMARY KEY,
          value TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS memories (
          id TEXT PRIMARY KEY,
          content TEXT NOT NULL,
          vector BLOB NOT NULL,
          tags_vector BLOB,
          container_tag TEXT NOT NULL,
          tags TEXT,
          type TEXT,
          created_at INTEGER NOT NULL,
          updated_at INTEGER NOT NULL,
          metadata TEXT,
          display_name TEXT,
          user_name TEXT,
          user_email TEXT,
          project_path TEXT,
          project_name TEXT,
          git_repo_url TEXT,
          is_pinned INTEGER DEFAULT 0,
          session_id TEXT,
          deleted_at INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_container_tag ON memories(container_tag);
        CREATE INDEX IF NOT EXISTS idx_type ON memories(type);
        CREATE INDEX IF NOT EXISTS idx_created_at ON memories(created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_is_pinned ON memories(is_pinned);
        CREATE INDEX IF NOT EXISTS idx_session_id ON memories(session_id);
        CREATE INDEX IF NOT EXISTS idx_deleted_at ON memories(deleted_at);
        "#,
    )?;

    // Tolerate databases produced by the TypeScript/Turso build.
    let columns: HashSet<String> = {
        let mut statement =
            conn.prepare("PRAGMA table_info(memories)")?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(1))?;
        let mut set = HashSet::new();
        for row in rows {
            set.insert(row?);
        }
        set
    };
    for (name, sql) in [
        (
            "session_id",
            "ALTER TABLE memories ADD COLUMN session_id TEXT",
        ),
        (
            "deleted_at",
            "ALTER TABLE memories ADD COLUMN deleted_at INTEGER",
        ),
        (
            "is_pinned",
            "ALTER TABLE memories ADD COLUMN is_pinned INTEGER DEFAULT 0",
        ),
    ] {
        if !columns.contains(name) {
            conn.execute(sql, []).ok();
        }
    }
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .optional()?
        .unwrap_or(0);
    if version < MEMORY_SCHEMA_VERSION {
        conn.execute_batch(&format!(
            "PRAGMA user_version = {MEMORY_SCHEMA_VERSION};"
        ))?;
    }
    Ok(())
}

/// Create the shard registry in `metadata.db`.
///
/// `UNIQUE(scope, scope_hash, shard_index)` makes shard creation idempotent: two
/// concurrent `add` calls race to insert the same row, and the loser just reuses
/// the winner's shard instead of creating a second file.
pub fn init_metadata(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS shards (
          id INTEGER PRIMARY KEY AUTOINCREMENT,
          scope TEXT NOT NULL,
          scope_hash TEXT NOT NULL,
          shard_index INTEGER NOT NULL,
          db_path TEXT NOT NULL,
          vector_count INTEGER DEFAULT 0,
          is_active INTEGER DEFAULT 1,
          created_at INTEGER NOT NULL,
          UNIQUE(scope, scope_hash, shard_index)
        );
        CREATE INDEX IF NOT EXISTS idx_active_shards
          ON shards(scope, scope_hash, is_active);
        CREATE TABLE IF NOT EXISTS tag_labels (
          container_tag TEXT PRIMARY KEY,
          display_name TEXT NOT NULL,
          updated_at INTEGER NOT NULL
        );
        PRAGMA user_version = 2;
        "#,
    )?;
    Ok(())
}

/// Create the user-profile tables used by `profile learn/show/history`.
///
/// Profiles are versioned through `user_profile_changelogs`, which stores a full
/// JSON snapshot per change. `is_active` exists so a profile can be "deleted"
/// without losing its history.
pub fn init_profiles(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS user_profiles (
          id TEXT PRIMARY KEY,
          user_id TEXT NOT NULL UNIQUE,
          display_name TEXT NOT NULL,
          user_name TEXT NOT NULL,
          user_email TEXT NOT NULL,
          profile_data TEXT NOT NULL,
          version INTEGER NOT NULL DEFAULT 1,
          created_at INTEGER NOT NULL,
          last_analyzed_at INTEGER NOT NULL,
          total_prompts_analyzed INTEGER NOT NULL DEFAULT 0,
          is_active BOOLEAN NOT NULL DEFAULT 1
        );
        CREATE TABLE IF NOT EXISTS user_profile_changelogs (
          id TEXT PRIMARY KEY,
          profile_id TEXT NOT NULL,
          version INTEGER NOT NULL,
          change_type TEXT NOT NULL,
          change_summary TEXT NOT NULL,
          profile_data_snapshot TEXT NOT NULL,
          created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_user_profiles_user_id ON user_profiles(user_id);
        CREATE INDEX IF NOT EXISTS idx_user_profiles_is_active ON user_profiles(is_active);
        CREATE INDEX IF NOT EXISTS idx_user_profile_changelogs_profile_id ON user_profile_changelogs(profile_id);
        CREATE INDEX IF NOT EXISTS idx_user_profile_changelogs_version ON user_profile_changelogs(version DESC);
        PRAGMA user_version = 1;
        "#,
    )?;
    Ok(())
}

/// Create the pending-prompt table used by `capture` without an explicit input.
///
/// The original plugin's hook writes prompts here; `capture --pending` drains
/// them, tracking `capture_attempts` so a malformed prompt is not retried
/// forever.
pub fn init_prompts(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS user_prompts (
          id TEXT PRIMARY KEY,
          session_id TEXT NOT NULL,
          message_id TEXT NOT NULL,
          project_path TEXT,
          content TEXT NOT NULL,
          created_at INTEGER NOT NULL,
          captured INTEGER DEFAULT 0,
          user_learning_captured BOOLEAN DEFAULT 0,
          linked_memory_id TEXT,
          capture_attempts INTEGER DEFAULT 0,
          provider_id TEXT,
          model_id TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_user_prompts_session ON user_prompts(session_id);
        CREATE INDEX IF NOT EXISTS idx_user_prompts_captured ON user_prompts(captured);
        CREATE INDEX IF NOT EXISTS idx_user_prompts_created ON user_prompts(created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_user_prompts_project ON user_prompts(project_path);
        CREATE INDEX IF NOT EXISTS idx_user_prompts_linked ON user_prompts(linked_memory_id);
        CREATE INDEX IF NOT EXISTS idx_user_prompts_user_learning ON user_prompts(user_learning_captured);
        CREATE TABLE IF NOT EXISTS pending_capture_evidence (
          prompt_id TEXT NOT NULL,
          part_key TEXT NOT NULL,
          content TEXT NOT NULL,
          updated_at INTEGER NOT NULL,
          ready INTEGER NOT NULL DEFAULT 0,
          PRIMARY KEY (prompt_id, part_key)
        );
        CREATE INDEX IF NOT EXISTS idx_pending_capture_updated ON pending_capture_evidence(updated_at);
        PRAGMA user_version = 3;
        "#,
    )?;
    Ok(())
}
