//! SQLite shard store: registry, shard discovery, vectors and search.
//!
//! # On-disk layout
//!
//! ```text
//! {storage}/metadata.db
//! {storage}/{users|projects}/{scope}_{hash16}_shard_{n}.db
//! ```
//!
//! The directory name and shard filename are part of the compatibility contract
//! with the TypeScript plugin. Do not "tidy" them.
//!
//! # Why shards
//!
//! Each project (or user) gets its own small SQLite file. This keeps a search
//! scoped to one project from scanning every other project's rows, makes
//! deleting a project as cheap as deleting a file, and avoids one giant WAL that
//! grows without bound. A shard is capped at `maxVectorsPerShard` (default
//! 50 000); a full shard is left read-only and the next index is created.
//!
//! # Why a registry
//!
//! `metadata.db` maps `(scope, scope_hash, shard_index)` to a relative `db_path`
//! and a cached `vector_count`. On open, [`Store::discover_shards`] also scans
//! the two scope directories and registers any shard file that is missing from
//! the registry — this is what makes a store copied from another machine (or
//! written by the TypeScript build) work without an explicit import.
//!
//! # Locking
//!
//! * `write_lock` (RwLock) serializes mutations across the whole store.
//! * `schema_lock` ensures each shard file is initialized once per process.
//! * `metadata_lock` protects registry inserts, including the UNIQUE race.
//! * `discover_lock` prevents two threads from scanning directories at once.
//!
//! SQLite itself is used in WAL mode with a 15-second busy timeout, so separate
//! processes (the plugin and this CLI) can interleave without corrupting data.

mod memory;
mod profile;
mod prompts;
mod schema;
mod vectors;

pub use memory::*;
pub use profile::ProfileSaveInput;
pub use vectors::*;

use crate::config::{Config, ensure_storage};
use crate::embedding::Embedder;
use crate::tags::Scope;
use anyhow::{Context, Result};
use parking_lot::{Mutex, RwLock};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};

pub struct Store {
    pub config: Config,
    root: PathBuf,
    pub embedder: Embedder,
    write_lock: RwLock<()>,
    schema_lock: Mutex<HashSet<PathBuf>>,
    metadata_lock: Mutex<()>,
    discover_lock: Mutex<()>,
    last_id: AtomicI64,
}

#[derive(Debug, Clone)]
pub struct Shard {
    pub id: i64,
    pub scope: Scope,
    pub scope_hash: String,
    pub shard_index: i64,
    pub db_path: PathBuf,
    pub vector_count: i64,
    pub is_active: bool,
    pub file_exists: bool,
}

impl Store {
    pub fn open(config: Config) -> Result<Self> {
        ensure_storage(&config)?;
        let embedder = Embedder::new(&config)?;
        let store = Self {
            root: config.storage_dir(),
            config,
            embedder,
            write_lock: RwLock::new(()),
            schema_lock: Mutex::new(HashSet::new()),
            metadata_lock: Mutex::new(()),
            discover_lock: Mutex::new(()),
            last_id: AtomicI64::new(0),
        };
        store.init_aux_databases()?;
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn init_aux_databases(&self) -> Result<()> {
        let _guard = self.metadata_lock.lock();
        let metadata =
            schema::open_connection(&self.metadata_path())?;
        schema::init_metadata(&metadata)?;
        let profiles =
            schema::open_connection(&self.profile_path())?;
        schema::init_profiles(&profiles)?;
        let prompts = schema::open_connection(&self.prompts_path())?;
        schema::init_prompts(&prompts)?;
        Ok(())
    }

    pub fn metadata_path(&self) -> PathBuf {
        self.root
            .join(&self.config.paths.metadata_db)
    }

    pub fn profile_path(&self) -> PathBuf {
        self.root
            .join(&self.config.paths.profiles_db)
    }

    pub fn prompts_path(&self) -> PathBuf {
        self.root
            .join(&self.config.paths.prompts_db)
    }

    fn scope_dir_name(
        &self,
        scope: Scope,
    ) -> &str {
        match scope {
            Scope::User => &self.config.paths.users_dir,
            Scope::Project => &self.config.paths.projects_dir,
        }
    }

    fn scope_dir(
        &self,
        scope: Scope,
    ) -> PathBuf {
        self.root
            .join(self.scope_dir_name(scope))
    }

    pub fn open_shard(
        &self,
        path: &Path,
    ) -> Result<Connection> {
        let conn = schema::open_connection(path)?;
        let needs_init = {
            let guard = self.schema_lock.lock();
            !guard.contains(path)
        };
        if needs_init {
            schema::init_shard(&conn)?;
            self.schema_lock
                .lock()
                .insert(path.to_path_buf());
        }
        Ok(conn)
    }

    pub fn shard_path(
        &self,
        scope: Scope,
        hash: &str,
        index: i64,
    ) -> Result<PathBuf> {
        if hash.len() != 16
            || !hash.chars().all(|c| {
                c.is_ascii_hexdigit() && !c.is_ascii_uppercase()
            })
        {
            return crate::error::bail_validation(
                "invalid scope hash: expected 16 lowercase hex characters",
            );
        }
        let dir = self.scope_dir(scope);
        Ok(dir.join(format!(
            "{}_{}_shard_{}.db",
            scope.as_str(),
            hash,
            index
        )))
    }

    pub fn list_shards(
        &self,
        scope: Option<Scope>,
        hash: Option<&str>,
    ) -> Result<Vec<Shard>> {
        self.discover_shards()?;
        let metadata =
            schema::open_connection(&self.metadata_path())?;
        let mut rows = Vec::new();
        let mut statement = metadata.prepare(
            "SELECT id, scope, scope_hash, shard_index, db_path, vector_count, is_active
             FROM shards
             WHERE (?1 IS NULL OR scope = ?1)
               AND (?2 IS NULL OR scope_hash = ?2)
             ORDER BY scope, scope_hash, shard_index",
        )?;
        let scope_value = scope.map(|s| s.as_str());
        let mut query =
            statement.query(params![scope_value, hash])?;
        while let Some(row) = query.next()? {
            let scope_text: String = row.get(1)?;
            let scope = if scope_text == "user" {
                Scope::User
            } else {
                Scope::Project
            };
            let db_path = self.scope_dir(scope).join(
                Path::new(&row.get::<_, String>(4)?)
                    .file_name()
                    .unwrap_or_default(),
            );
            if !db_path.exists() {
                continue;
            }
            rows.push(Shard {
                id: row.get(0)?,
                scope,
                scope_hash: row.get(2)?,
                shard_index: row.get(3)?,
                db_path,
                vector_count: row.get(5)?,
                is_active: row.get::<_, i64>(6)? == 1,
                file_exists: true,
            });
        }
        Ok(rows)
    }

    pub fn current_project_shards(
        &self,
        hash: &str,
    ) -> Result<Vec<Shard>> {
        self.list_shards(Some(Scope::Project), Some(hash))
    }

    pub fn all_scope_shards(
        &self,
        scope: Scope,
    ) -> Result<Vec<Shard>> {
        self.list_shards(Some(scope), None)
    }

    /// Register shard files copied into the storage tree by hand/import/migrate.
    fn discover_shards(&self) -> Result<()> {
        let _guard = self.discover_lock.lock();
        let metadata =
            schema::open_connection(&self.metadata_path())?;
        for scope in [Scope::User, Scope::Project] {
            let dir = self.scope_dir(scope);
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .extension()
                    .and_then(|v| v.to_str())
                    != Some("db")
                {
                    continue;
                }
                let stem = path
                    .file_stem()
                    .and_then(|v| v.to_str())
                    .unwrap_or_default();
                let Some((scope_text, hash, index)) =
                    parse_shard_filename(stem)
                else {
                    continue;
                };
                if scope_text != scope.as_str() {
                    continue;
                }
                let exists: Option<i64> = metadata
                    .query_row(
                        "SELECT id FROM shards WHERE scope=?1 AND scope_hash=?2 AND shard_index=?3",
                        params![scope_text, hash, index],
                        |row| row.get(0),
                    )
                    .optional()?;
                if exists.is_none() {
                    let count = self
                        .open_shard(&path)
                        .ok()
                        .and_then(|conn| {
                            conn.query_row(
                                "SELECT COUNT(*) FROM memories",
                                [],
                                |r| r.get::<_, i64>(0),
                            )
                            .ok()
                        })
                        .unwrap_or(0);
                    metadata.execute(
                        "INSERT OR IGNORE INTO shards
                         (scope, scope_hash, shard_index, db_path, vector_count, is_active, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6)",
                        params![
                            scope_text,
                            hash,
                            index,
                            format!("{}/{stem}.db", self.scope_dir_name(scope)),
                            count,
                            now_ms()
                        ],
                    )?;
                }
            }
        }
        Ok(())
    }

    pub fn get_write_shard(
        &self,
        scope: Scope,
        hash: &str,
    ) -> Result<Shard> {
        let shards = self.list_shards(Some(scope), Some(hash))?;
        if let Some(last) = shards.last() {
            let count = self
                .open_shard(&last.db_path)?
                .query_row(
                    "SELECT COUNT(*) FROM memories",
                    [],
                    |row| row.get::<_, i64>(0),
                )?;
            if count < self.config.max_vectors_per_shard as i64 {
                self.update_shard_count(last.id, count)?;
                return Ok(last.clone());
            }
            return self.create_shard(
                scope,
                hash,
                last.shard_index + 1,
            );
        }
        self.create_shard(scope, hash, 0)
    }

    fn create_shard(
        &self,
        scope: Scope,
        hash: &str,
        index: i64,
    ) -> Result<Shard> {
        let _guard = self.metadata_lock.lock();
        let path = self.shard_path(scope, hash, index)?;
        {
            let conn = self.open_shard(&path)?;
            let now = now_ms().to_string();
            let dimensions = self.config.dimensions().to_string();
            let fingerprint = self.config.embedding_fingerprint();
            // Write both the original TypeScript key names and the shorter
            // aliases so either build can read the shard without re-embedding.
            conn.execute(
                "INSERT OR REPLACE INTO shard_metadata (key, value) VALUES
                 ('created_at', ?4),
                 ('embedding_dimensions', ?1),
                 ('embedding_model', ?2),
                 ('embedding_config_fingerprint', ?3),
                 ('dimensions', ?1),
                 ('fingerprint', ?3)",
                params![dimensions, self.config.embedding_model, fingerprint, now],
            )?;
        }
        let metadata =
            schema::open_connection(&self.metadata_path())?;
        let stored = format!(
            "{}/{}",
            self.scope_dir_name(scope),
            path.file_name()
                .and_then(|v| v.to_str())
                .unwrap_or("shard.db")
        );
        if let Err(error) = metadata.execute(
            "INSERT INTO shards
             (scope, scope_hash, shard_index, db_path, vector_count, is_active, created_at)
             VALUES (?1, ?2, ?3, ?4, 0, 1, ?5)",
            params![scope.as_str(), hash, index, stored, now_ms()],
        ) {
            let message = error.to_string();
            if !message.contains("UNIQUE") && !message.contains("constraint") {
                return Err(error.into());
            }
        }
        let id: i64 = metadata.query_row(
            "SELECT id FROM shards WHERE scope=?1 AND scope_hash=?2 AND shard_index=?3",
            params![scope.as_str(), hash, index],
            |row| row.get(0),
        )?;
        Ok(Shard {
            id,
            scope,
            scope_hash: hash.to_string(),
            shard_index: index,
            db_path: path,
            vector_count: 0,
            is_active: true,
            file_exists: true,
        })
    }

    pub fn update_shard_count(
        &self,
        shard_id: i64,
        count: i64,
    ) -> Result<()> {
        let metadata =
            schema::open_connection(&self.metadata_path())?;
        metadata.execute(
            "UPDATE shards SET vector_count=?1 WHERE id=?2",
            params![count, shard_id],
        )?;
        Ok(())
    }

    pub fn with_write<T>(
        &self,
        operation: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let _guard = self.write_lock.write();
        operation()
    }

    pub fn new_id(&self) -> String {
        let now = now_ms();
        let last = self
            .last_id
            .fetch_add(1, Ordering::Relaxed);
        let random = uuid::Uuid::new_v4()
            .simple()
            .to_string();
        format!("mem_{now}_{last}_{}", &random[..8])
    }

    pub fn find_by_id(
        &self,
        id: &str,
    ) -> Result<Option<FoundMemory>> {
        use rayon::prelude::*;
        let shards = self.list_shards(None, None)?;
        let hits: Vec<Option<FoundMemory>> = shards
            .par_iter()
            .map(|shard| {
                let conn = self.open_shard(&shard.db_path)?;
                let row = load_row_by_id(&conn, id)?;
                Ok(row.map(|row| FoundMemory {
                    shard: shard.clone(),
                    row,
                }))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(hits.into_iter().flatten().next())
    }
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn parse_shard_filename(stem: &str) -> Option<(&str, &str, i64)> {
    let mut parts = stem.split('_');
    let scope = parts.next()?;
    if scope != "user" && scope != "project" {
        return None;
    }
    let hash = parts.next()?;
    if hash.len() != 16
        || !hash
            .chars()
            .all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    if parts.next()? != "shard" {
        return None;
    }
    let index = parts.next()?.parse().ok()?;
    Some((scope, hash, index))
}

#[derive(Debug, Clone)]
pub struct FoundMemory {
    pub shard: Shard,
    pub row: MemoryRecord,
}

#[derive(Debug, Clone)]
pub struct MemoryRecord {
    pub id: String,
    pub content: String,
    pub vector: Vec<f32>,
    pub tags_vector: Option<Vec<f32>>,
    pub container_tag: String,
    pub tags: Option<String>,
    pub memory_type: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub metadata: Option<String>,
    pub display_name: Option<String>,
    pub user_name: Option<String>,
    pub user_email: Option<String>,
    pub project_path: Option<String>,
    pub project_name: Option<String>,
    pub git_repo_url: Option<String>,
    pub is_pinned: bool,
    pub session_id: Option<String>,
    pub deleted_at: Option<i64>,
}

pub fn load_row_by_id(
    conn: &Connection,
    id: &str,
) -> Result<Option<MemoryRecord>> {
    let mut statement = conn.prepare(
        "SELECT id, content, vector, tags_vector, container_tag, tags, type, created_at, updated_at,
                metadata, display_name, user_name, user_email, project_path, project_name,
                git_repo_url, is_pinned, session_id, deleted_at
         FROM memories WHERE id=?1 LIMIT 1",
    )?;
    let row = statement
        .query_row(params![id], row_to_memory)
        .optional()
        .context("read memory row")?;
    Ok(row)
}

pub(crate) fn row_to_memory(
    row: &rusqlite::Row<'_>
) -> rusqlite::Result<MemoryRecord> {
    let vector_blob: Vec<u8> = row.get(2)?;
    let tags_blob: Option<Vec<u8>> = row.get(3)?;
    Ok(MemoryRecord {
        id: row.get(0)?,
        content: row.get(1)?,
        vector: blob_to_vec(&vector_blob),
        tags_vector: tags_blob.map(|blob| blob_to_vec(&blob)),
        container_tag: row.get(4)?,
        tags: row.get(5)?,
        memory_type: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
        metadata: row.get(9)?,
        display_name: row.get(10)?,
        user_name: row.get(11)?,
        user_email: row.get(12)?,
        project_path: row.get(13)?,
        project_name: row.get(14)?,
        git_repo_url: row.get(15)?,
        is_pinned: row
            .get::<_, Option<i64>>(16)?
            .unwrap_or(0)
            == 1,
        session_id: row.get(17)?,
        deleted_at: row.get(18)?,
    })
}
