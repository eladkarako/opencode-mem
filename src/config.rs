//! Configuration loading. Mirrors the original JSONC config, but only the
//! settings that matter for the console build are kept.
//!
//! # Where the config comes from
//!
//! 1. `--config <path>` when given (relative paths resolve against the current
//!    directory).
//! 2. otherwise [`crate::paths`] searches the OpenCode config locations
//!    (`opencode.jsonc`, `opencode.json`, `~/.config/opencode/...`, ...).
//! 3. otherwise all defaults.
//!
//! Missing config is not an error. A config file that exists but cannot be
//! parsed **is** an error (exit 3), because silently ignoring a typo in
//! `storagePath` could create a second, empty memory store.
//!
//! # JSONC and JSON5
//!
//! OpenCode's config is JSONC: comments, trailing commas and unquoted-ish keys
//! are accepted. The file is parsed with `json5` after stripping nothing, so
//! `//`, `/* */`, trailing commas and single quotes all work. This is the same
//! dialect the TypeScript plugin reads.
//!
//! # Relative paths
//!
//! Every path-like value (`storagePath`, `markdownPath`, `cacheDir`, ...) may be
//! relative. It is resolved **against the config file's directory**, not the
//! process working directory, so `opencode.jsonc` can live in a repository and
//! keep working from any subdirectory. `~` expands to the user's home.
//!
//! # Secrets
//!
//! `embeddingApiKey`, `memoryApiKey` and friends accept three forms:
//!
//! * `env://NAME` — read environment variable `NAME` (missing variable is a
//!   config error, not an empty key);
//! * `file:///path/to/secret` — read the file and trim its trailing newline;
//! * a literal string.
//!
//! This lets a checked-in config reference a secret without embedding it.
//!
//! # Environment overrides
//!
//! A few values can be overridden after loading: `OPENCODE_MEM_EMBEDDING_MODEL`
//! wins over `embeddingModel`, `OPENCODE_MEM_STORAGE_DIR` over `storagePath`,
//! and the remaining `OPENCODE_MEM_*` path variables are consumed while
//! building [`crate::paths::PathSettings`]. See `opencode-mem --help` for the
//! exact list with effective values.

use crate::paths::{PathSettings, resolve_path_with};
use anyhow::Result;
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub storage_path: String,
    pub memory_backend: String,
    pub markdown_path: Option<String>,
    pub user_email_override: String,
    pub user_name_override: String,

    pub embedding_model: String,
    pub embedding_dimensions: Option<usize>,
    pub embedding_api_url: Option<String>,
    pub embedding_api_key: Option<String>,
    pub embedding_use_task_prefixes: bool,
    pub embedding_query_prefix: Option<String>,
    pub embedding_document_prefix: Option<String>,
    pub embedding_pooling: Option<String>,
    pub embedding_dtype: Option<String>,
    pub embedding_idle_timeout_ms: u64,

    pub similarity_threshold: f32,
    pub max_memories: usize,
    pub inject_profile: bool,
    pub container_tag_prefix: String,

    pub auto_capture_enabled: bool,
    pub auto_capture_max_retries: u32,
    pub auto_capture_max_context_bytes: usize,
    pub auto_capture_language: String,
    pub auto_capture_idle_delay_ms: u64,
    pub update_on_capture_enabled: bool,
    pub update_on_capture_similarity_threshold: f32,
    pub update_on_capture_max_candidates: usize,

    pub memory_provider: String,
    pub memory_model: Option<String>,
    pub memory_api_url: Option<String>,
    pub memory_api_key: Option<String>,
    pub memory_temperature: Option<f32>,
    pub memory_extra_params:
        serde_json::Map<String, serde_json::Value>,
    pub force_tool_choice: bool,
    pub opencode_provider: Option<String>,
    pub opencode_model: Option<String>,
    pub opencode_timeout_ms: u64,

    pub max_vectors_per_shard: u64,
    pub auto_cleanup_enabled: bool,
    pub auto_cleanup_retention_days: u64,
    pub deduplication_enabled: bool,
    pub deduplication_similarity_threshold: f32,

    pub user_profile_analysis_interval: u64,
    pub user_profile_max_context_bytes: usize,
    pub user_profile_inject_preferences: usize,
    pub user_profile_inject_patterns: usize,
    pub user_profile_inject_workflows: usize,
    pub user_profile_validation_enabled: bool,

    pub memory: MemoryConfig,
    pub chat_message: ChatMessageConfig,
    pub dreaming: DreamingConfig,

    /// Resolved filesystem layout. Never serialized into the JSONC file.
    #[serde(skip)]
    pub paths: PathSettings,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MemoryConfig {
    pub default_scope: String,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChatMessageConfig {
    pub enabled: bool,
    pub max_memories: usize,
    pub exclude_current_session: bool,
    pub max_age_days: Option<u64>,
    pub recall: String,
    pub recall_scope: String,
    pub similarity_threshold: Option<f32>,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DreamingConfig {
    pub enabled: bool,
    pub interval_hours: u64,
    pub max_groups_per_run: usize,
    pub trash_retention_days: u64,
    pub related_threshold: f32,
    pub cross_project: bool,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            default_scope: "project".into(),
        }
    }
}

impl Default for ChatMessageConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_memories: 3,
            exclude_current_session: true,
            max_age_days: None,
            recall: "relevant".into(),
            recall_scope: "default".into(),
            similarity_threshold: None,
        }
    }
}

impl Default for DreamingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_hours: 24,
            max_groups_per_run: 5,
            trash_retention_days: 30,
            related_threshold: 0.75,
            cross_project: false,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        let paths = PathSettings::standard();
        Self {
            storage_path: paths
                .default_storage_path()
                .to_string_lossy()
                .into_owned(),
            memory_backend: "database".into(),
            markdown_path: None,
            user_email_override: String::new(),
            user_name_override: String::new(),
            // Builds without `local-embedding` default to the deterministic
            // lexical embedder; the constant lives in `paths` so `--help` and
            // config defaults cannot drift apart.
            embedding_model: crate::paths::defaults::EMBEDDING_MODEL
                .into(),
            embedding_dimensions: None,
            embedding_api_url: None,
            embedding_api_key: None,
            embedding_use_task_prefixes: true,
            embedding_query_prefix: None,
            embedding_document_prefix: None,
            embedding_pooling: None,
            embedding_dtype: None,
            embedding_idle_timeout_ms: 600_000,
            similarity_threshold: 0.6,
            max_memories: 10,
            inject_profile: true,
            container_tag_prefix: "opencode".into(),
            auto_capture_enabled: true,
            auto_capture_max_retries: 3,
            auto_capture_max_context_bytes: 131_072,
            auto_capture_language: "auto".into(),
            auto_capture_idle_delay_ms: 10_000,
            update_on_capture_enabled: false,
            update_on_capture_similarity_threshold: 0.75,
            update_on_capture_max_candidates: 5,
            memory_provider: "openai-chat".into(),
            memory_model: None,
            memory_api_url: None,
            memory_api_key: None,
            memory_temperature: None,
            memory_extra_params: serde_json::Map::new(),
            force_tool_choice: true,
            opencode_provider: None,
            opencode_model: None,
            opencode_timeout_ms: 90_000,
            max_vectors_per_shard: 50_000,
            auto_cleanup_enabled: true,
            auto_cleanup_retention_days: 30,
            deduplication_enabled: true,
            deduplication_similarity_threshold: 0.9,
            user_profile_analysis_interval: 10,
            user_profile_max_context_bytes: 32_768,
            user_profile_inject_preferences: 5,
            user_profile_inject_patterns: 5,
            user_profile_inject_workflows: 3,
            user_profile_validation_enabled: false,
            memory: MemoryConfig::default(),
            chat_message: ChatMessageConfig::default(),
            dreaming: DreamingConfig::default(),
            paths,
        }
    }
}

pub struct LoadedConfig {
    pub config: Config,
    pub source: Option<PathBuf>,
    pub config_dir: PathBuf,
}

impl Config {
    /// Load using environment overrides.
    pub fn load(explicit: Option<&Path>) -> Result<LoadedConfig> {
        Self::load_with(PathSettings::from_env()?, explicit)
    }

    /// Load with an explicit path layout. Kept separate so tests never mutate
    /// process-global environment variables.
    pub fn load_with(
        paths: PathSettings,
        explicit: Option<&Path>,
    ) -> Result<LoadedConfig> {
        let base = crate::paths::cwd();
        fs::create_dir_all(&paths.config_dir).map_err(|error| {
            crate::error::app(
                crate::error::ErrorKind::Config,
                format!(
                    "create config directory {}: {error}",
                    paths.config_dir.display()
                ),
            )
        })?;
        fs::create_dir_all(&paths.data_dir).map_err(|error| {
            crate::error::app(
                crate::error::ErrorKind::Config,
                format!(
                    "create data directory {}: {error}",
                    paths.data_dir.display()
                ),
            )
        })?;

        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(path) = explicit {
            let path = crate::paths::resolve_path_from_path(
                path,
                &paths.home,
                &base,
            )?;
            if !path.is_file() {
                return crate::error::bail_config(format!(
                    "config file not found: {}",
                    path.display()
                ));
            }
            candidates.push(path);
        }
        if let Ok(value) = std::env::var(crate::paths::env::CONFIG) {
            let value = value.trim();
            if !value.is_empty() {
                let path =
                    resolve_path_with(value, &paths.home, &base)?;
                if !path.is_file() {
                    return crate::error::bail_config(format!(
                        "{} points to a missing file: {}",
                        crate::paths::env::CONFIG,
                        path.display()
                    ));
                }
                candidates.push(path);
            }
        }
        candidates.push(paths.config_primary());
        candidates.push(paths.config_fallback());

        let mut source = None;
        let mut config = Config::default();
        for candidate in &candidates {
            if candidate.is_file() {
                let text = fs::read_to_string(candidate).map_err(
                    |error| {
                        crate::error::app(
                            crate::error::ErrorKind::Config,
                            format!(
                                "read {}: {error}",
                                candidate.display()
                            ),
                        )
                    },
                )?;
                let mut parsed: Config = json5::from_str(&text)
                    .map_err(|error| {
                        crate::error::app(
                            crate::error::ErrorKind::Config,
                            format!(
                                "parse {}: {error}",
                                candidate.display()
                            ),
                        )
                    })?;
                // Empty strings in the template mean "unset".
                parsed.memory_api_url =
                    non_empty(parsed.memory_api_url);
                parsed.memory_api_key =
                    non_empty(parsed.memory_api_key);
                parsed.memory_model = non_empty(parsed.memory_model);
                parsed.embedding_api_url =
                    non_empty(parsed.embedding_api_url);
                parsed.embedding_api_key =
                    non_empty(parsed.embedding_api_key);
                parsed.markdown_path =
                    non_empty(parsed.markdown_path);
                config = parsed;
                source = Some(candidate.clone());
                break;
            }
        }

        let created = source.is_none();
        if created {
            write_template(
                &paths.config_primary(),
                &paths.default_storage_path(),
            )?;
        }
        apply_embedding_model_override(
            &mut config,
            std::env::var(crate::paths::env::EMBEDDING_MODEL).ok(),
        );

        // Relative `storagePath`/`markdownPath` values resolve against the
        // directory that contains the config file, which is what users mean by
        // "next to the config".
        let config_base = source
            .as_ref()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| paths.config_dir.clone());
        config.paths = paths.clone();
        config.resolve_paths(!created, &config_base)?;
        Ok(LoadedConfig {
            config,
            source,
            config_dir: paths.config_dir,
        })
    }

    fn resolve_paths(
        &mut self,
        loaded_from_file: bool,
        base: &Path,
    ) -> Result<()> {
        let paths = self.paths.clone();

        if let Some(dimensions) = self.embedding_dimensions
            && (dimensions == 0 || dimensions > 65_536)
        {
            return crate::error::bail_config(format!(
                "embeddingDimensions must be between 1 and 65536, got {dimensions}"
            ));
        }

        self.storage_path = if let Some(path) =
            &paths.storage_override
        {
            path.to_string_lossy().into_owned()
        } else if !loaded_from_file
            || self.storage_path.trim().is_empty()
        {
            paths
                .data_dir
                .join(crate::paths::defaults::DATA_SUBDIR)
                .to_string_lossy()
                .into_owned()
        } else {
            resolve_path_with(&self.storage_path, &paths.home, base)
                .map_err(|error| {
                    crate::error::app(
                        crate::error::ErrorKind::Config,
                        format!(
                            "invalid storagePath {:?}: {error}",
                            self.storage_path
                        ),
                    )
                })?
                .to_string_lossy()
                .into_owned()
        };

        self.markdown_path = if let Some(path) =
            &paths.markdown_override
        {
            Some(path.to_string_lossy().into_owned())
        } else if let Some(path) = &self.markdown_path {
            Some(
                resolve_path_with(path, &paths.home, base)
                    .map_err(|error| {
                        crate::error::app(
                            crate::error::ErrorKind::Config,
                            format!("invalid markdownPath {path:?}: {error}"),
                        )
                    })?
                    .to_string_lossy()
                    .into_owned(),
            )
        } else {
            None
        };

        if self.is_markdown_backend() && self.markdown_path.is_none()
        {
            return crate::error::bail_config(
                "memoryBackend \"markdown\" requires markdownPath or OPENCODE_MEM_MARKDOWN_DIR",
            );
        }

        self.embedding_api_key = resolve_secret_with_base(
            self.embedding_api_key.as_deref(),
            &paths.home,
            base,
            |name| std::env::var(name).ok(),
        )?;
        self.memory_api_key = resolve_secret_with_base(
            self.memory_api_key.as_deref(),
            &paths.home,
            base,
            |name| std::env::var(name).ok(),
        )?;
        Ok(())
    }

    /// Absolute storage root (`storagePath` after resolution).
    ///
    /// # Examples
    ///
    /// ```
    /// use opencode_mem::config::Config;
    ///
    /// let config = Config::default();
    /// assert_eq!(config.storage_dir().to_string_lossy(), config.storage_path);
    /// ```
    pub fn storage_dir(&self) -> PathBuf {
        PathBuf::from(&self.storage_path)
    }

    /// Model cache directory.
    ///
    /// Defaults to `<storage>/.cache` so downloaded ONNX weights live next to
    /// the memories they describe and `opencode-mem` never writes a stray
    /// `.fastembed_cache` into the current directory.
    ///
    /// # Examples
    ///
    /// ```
    /// use opencode_mem::config::Config;
    ///
    /// let config = Config::default();
    /// assert!(config.cache_dir().ends_with(".cache"));
    /// ```
    pub fn cache_dir(&self) -> PathBuf {
        self.paths
            .cache_override
            .clone()
            .unwrap_or_else(|| {
                self.storage_dir()
                    .join(crate::paths::defaults::CACHE_DIR)
            })
    }

    /// Effective embedding dimension count.
    ///
    /// An explicit `embeddingDimensions` wins when it is in `1..=65536`;
    /// otherwise the model preset is used. Unknown models default to 768,
    /// which is the original plugin's fallback and the dimension of the default
    /// Nomic model.
    ///
    /// # Examples
    ///
    /// ```
    /// use opencode_mem::config::Config;
    ///
    /// let mut config = Config {
    ///     embedding_model: "Xenova/bge-m3".into(),
    ///     ..Config::default()
    /// };
    /// assert_eq!(config.dimensions(), 1024);
    ///
    /// config.embedding_dimensions = Some(512);
    /// assert_eq!(config.dimensions(), 512);
    ///
    /// config.embedding_dimensions = Some(0); // invalid, ignored
    /// assert_eq!(config.dimensions(), 1024);
    /// ```
    pub fn dimensions(&self) -> usize {
        self.embedding_dimensions
            .filter(|value| *value > 0 && *value <= 65_536)
            .unwrap_or_else(|| {
                dimensions_for_model(&self.embedding_model)
            })
    }

    pub fn is_markdown_backend(&self) -> bool {
        self.memory_backend
            .eq_ignore_ascii_case("markdown")
    }

    /// Normalized default scope: only `all-projects` is special; anything else
    /// becomes `project`.
    ///
    /// # Examples
    ///
    /// ```
    /// use opencode_mem::config::{Config, MemoryConfig};
    ///
    /// let config = Config {
    ///     memory: MemoryConfig { default_scope: "all-projects".into() },
    ///     ..Config::default()
    /// };
    /// assert_eq!(config.default_scope(), "all-projects");
    ///
    /// let config = Config {
    ///     memory: MemoryConfig { default_scope: "typo".into() },
    ///     ..Config::default()
    /// };
    /// assert_eq!(config.default_scope(), "project");
    /// ```
    pub fn default_scope(&self) -> &str {
        match self.memory.default_scope.as_str() {
            "all-projects" => "all-projects",
            _ => "project",
        }
    }

    /// Whether an OpenAI-compatible embedding URL is configured.
    ///
    /// The API key is optional: local llama.cpp/Ollama-style servers usually do
    /// not need one, so a URL alone switches the backend to remote.
    ///
    /// # Examples
    ///
    /// ```
    /// use opencode_mem::config::Config;
    ///
    /// let mut config = Config::default();
    /// assert!(!config.embedding_remote());
    /// config.embedding_api_url = Some("http://127.0.0.1:8080/v1".into());
    /// assert!(config.embedding_remote());
    /// ```
    pub fn embedding_remote(&self) -> bool {
        self.embedding_api_url.is_some()
    }

    /// Whether the deterministic lexical backend was requested.
    ///
    /// All of `builtin/hash`, `builtin`, `hash` and `feature-hash` are accepted
    /// so a config written for an older build keeps working.
    ///
    /// # Examples
    ///
    /// ```
    /// use opencode_mem::config::Config;
    ///
    /// let config = Config {
    ///     embedding_model: "builtin/hash".into(),
    ///     ..Config::default()
    /// };
    /// assert!(config.embedding_builtin());
    ///
    /// let config = Config {
    ///     embedding_model: "feature-hash".into(),
    ///     ..Config::default()
    /// };
    /// assert!(config.embedding_builtin());
    /// ```
    pub fn embedding_builtin(&self) -> bool {
        matches!(
            self.embedding_model
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "builtin/hash" | "builtin" | "hash" | "feature-hash"
        )
    }

    pub fn llm_configured(&self) -> bool {
        // API keys are optional so local OpenAI-compatible servers work too.
        self.memory_api_url.is_some() && self.memory_model.is_some()
    }

    /// Pooling mode implied by the model family, matching the original presets.
    ///
    /// `embeddingPooling` overrides the preset. The value is only used by
    /// remote models and by the fingerprint; fastembed applies its own pooling
    /// for local ONNX models, so changing it for a local model triggers a
    /// fingerprint mismatch and suggests `migrate --reembed`.
    ///
    /// # Examples
    ///
    /// ```
    /// use opencode_mem::config::Config;
    ///
    /// let mut config = Config {
    ///     embedding_model: "Xenova/bge-m3".into(),
    ///     ..Config::default()
    /// };
    /// assert_eq!(config.pooling(), "cls");
    /// config.embedding_pooling = Some("mean".into());
    /// assert_eq!(config.pooling(), "mean");
    /// ```
    pub fn pooling(&self) -> &str {
        if let Some(value) = &self.embedding_pooling {
            return value;
        }
        embedding_preset(&self.embedding_model)
            .map(|preset| preset.pooling)
            .unwrap_or("mean")
    }

    /// NUL-joined fingerprint in the exact format the TypeScript build writes to
    /// `shard_metadata.embedding_config_fingerprint`.
    ///
    /// Seven fields: model, pooling, query prefix, document prefix,
    /// use-task-prefixes flag (`1`/`0`), dtype and dimensions. Any change that
    /// would make old vectors incomparable changes the fingerprint; `search`
    /// uses that to warn instead of silently returning nonsense, and
    /// `migrate --reembed` rewrites the vectors.
    ///
    /// # Examples
    ///
    /// ```
    /// use opencode_mem::config::Config;
    ///
    /// let config = Config::default();
    /// let fingerprint = config.embedding_fingerprint();
    /// let fields: Vec<&str> = fingerprint.split('\0').collect();
    /// assert_eq!(fields.len(), 7);
    /// assert_eq!(fields[0], config.embedding_model);
    /// assert_eq!(fields[6], config.dimensions().to_string());
    /// ```
    pub fn embedding_fingerprint(&self) -> String {
        [
            self.embedding_model.clone(),
            self.pooling().to_string(),
            self.configured_prefix(EmbedTaskKind::Query),
            self.configured_prefix(EmbedTaskKind::Document),
            if self.embedding_use_task_prefixes {
                "1".to_string()
            } else {
                "0".to_string()
            },
            self.embedding_dtype
                .clone()
                .unwrap_or_default(),
            self.dimensions().to_string(),
        ]
        .join("\0")
    }

    /// Prefix prepended to search queries before embedding.
    ///
    /// Resolution order: explicit `embeddingQueryPrefix`, model preset (for
    /// example E5's `query: `), then the Nomic `search_query: ` convention when
    /// `embeddingUseTaskPrefixes` is true. Empty means no prefix.
    ///
    /// # Examples
    ///
    /// ```
    /// use opencode_mem::config::Config;
    ///
    /// let config = Config {
    ///     embedding_model: "intfloat/multilingual-e5-base".into(),
    ///     ..Config::default()
    /// };
    /// assert_eq!(config.query_prefix(), "query: ");
    /// assert_eq!(config.document_prefix(), "passage: ");
    ///
    /// let config = Config {
    ///     embedding_model: "Xenova/nomic-embed-text-v1".into(),
    ///     ..Config::default()
    /// };
    /// assert_eq!(config.query_prefix(), "search_query: ");
    /// ```
    pub fn query_prefix(&self) -> String {
        self.task_prefix(EmbedTaskKind::Query)
    }

    /// Prefix prepended to stored memories before embedding (see
    /// [`Config::query_prefix`]).
    pub fn document_prefix(&self) -> String {
        self.task_prefix(EmbedTaskKind::Document)
    }

    /// Explicit config prefix, else the model preset, else empty. This matches
    /// the resolved `CONFIG.embeddingQueryPrefix`/`DocumentPrefix` values.
    fn configured_prefix(
        &self,
        task: EmbedTaskKind,
    ) -> String {
        let explicit = match task {
            EmbedTaskKind::Query => &self.embedding_query_prefix,
            EmbedTaskKind::Document => {
                &self.embedding_document_prefix
            }
        };
        if let Some(prefix) = explicit {
            return prefix.clone();
        }
        if let Some(preset) = embedding_preset(&self.embedding_model)
        {
            let preset_prefix = match task {
                EmbedTaskKind::Query => preset.query_prefix,
                EmbedTaskKind::Document => preset.document_prefix,
            };
            if let Some(prefix) = preset_prefix {
                return prefix.to_string();
            }
        }
        String::new()
    }

    fn task_prefix(
        &self,
        task: EmbedTaskKind,
    ) -> String {
        let configured = self.configured_prefix(task);
        if !configured.is_empty() {
            return configured;
        }
        if self.embedding_use_task_prefixes
            && self
                .embedding_model
                .to_ascii_lowercase()
                .contains("nomic")
        {
            task.nomic_prefix().to_string()
        } else {
            String::new()
        }
    }
}

#[derive(Clone, Copy)]
enum EmbedTaskKind {
    Query,
    Document,
}

impl EmbedTaskKind {
    fn nomic_prefix(self) -> &'static str {
        match self {
            EmbedTaskKind::Query => "search_query: ",
            EmbedTaskKind::Document => "search_document: ",
        }
    }
}

struct EmbeddingPreset {
    pooling: &'static str,
    query_prefix: Option<&'static str>,
    document_prefix: Option<&'static str>,
}

/// Substring model presets mirroring `getEmbeddingModelPreset` in the original.
fn embedding_preset(model: &str) -> Option<EmbeddingPreset> {
    let id = model.to_ascii_lowercase();
    if id.contains("bge-m3") {
        return Some(EmbeddingPreset {
            pooling: "cls",
            query_prefix: Some(""),
            document_prefix: Some(""),
        });
    }
    if id.contains("multilingual-e5") || id.contains("e5-") {
        return Some(EmbeddingPreset {
            pooling: "mean",
            query_prefix: Some("query: "),
            document_prefix: Some("passage: "),
        });
    }
    if id.contains("qwen3-embedding") {
        return Some(EmbeddingPreset {
            pooling: "last_token",
            query_prefix: Some(
                "Instruct: Given a web search query, retrieve relevant passages that answer the query\nQuery: ",
            ),
            document_prefix: Some(""),
        });
    }
    if id.contains("jina-embeddings") {
        return Some(EmbeddingPreset {
            pooling: "mean",
            query_prefix: Some(""),
            document_prefix: Some(""),
        });
    }
    if id.contains("nomic-embed") {
        return Some(EmbeddingPreset {
            pooling: "mean",
            query_prefix: None,
            document_prefix: None,
        });
    }
    None
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

/// Apply `OPENCODE_MEM_EMBEDDING_MODEL`, which wins over `embeddingModel` from
/// the JSONC file. A separate function keeps the precedence testable without
/// mutating process-global environment variables.
fn apply_embedding_model_override(
    config: &mut Config,
    value: Option<String>,
) {
    if let Some(value) = value {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            config.embedding_model = trimmed.to_string();
        }
    }
}

pub fn expand_path(input: &str) -> Result<PathBuf> {
    let home = dirs::home_dir()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    crate::paths::resolve_path_with(
        input,
        &home,
        &crate::paths::cwd(),
    )
    .map_err(|error| {
        crate::error::app(
            crate::error::ErrorKind::Config,
            error.to_string(),
        )
    })
}

/// Testable secret resolver: `env://NAME`, `file://PATH`, or a literal.
fn resolve_secret_with<F>(
    value: Option<&str>,
    home: &Path,
    lookup: F,
) -> Result<Option<String>>
where
    F: Fn(&str) -> Option<String>,
{
    resolve_secret_with_base(
        value,
        home,
        &crate::paths::cwd(),
        lookup,
    )
}

/// [`resolve_secret_with`] with an explicit base directory for relative
/// `file://` paths.
fn resolve_secret_with_base<F>(
    value: Option<&str>,
    home: &Path,
    base: &Path,
    lookup: F,
) -> Result<Option<String>>
where
    F: Fn(&str) -> Option<String>,
{
    let Some(value) = value else { return Ok(None) };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if let Some(name) = trimmed.strip_prefix("env://") {
        return Ok(lookup(name).filter(|value| !value.is_empty()));
    }
    if let Some(path) = trimmed.strip_prefix("file://") {
        let path = crate::paths::resolve_path_with(path, home, base)
            .map_err(|error| {
                crate::error::app(
                    crate::error::ErrorKind::Config,
                    format!(
                        "invalid secret file path {path:?}: {error}"
                    ),
                )
            })?;
        let text = fs::read_to_string(&path).map_err(|error| {
            crate::error::app(
                crate::error::ErrorKind::Config,
                format!(
                    "read secret file {}: {error}",
                    path.display()
                ),
            )
        })?;
        return Ok(Some(text.trim().to_string())
            .filter(|value| !value.is_empty()));
    }
    Ok(Some(trimmed.to_string()))
}

/// First 16 lowercase hex characters of SHA-256.
///
/// Identity hashes, shard filenames and changelog ids all use this length. It
/// is not a security boundary; it is a stable, filesystem-safe 64-bit-ish name
/// that matches the TypeScript build byte for byte.
///
/// # Examples
///
/// ```
/// use opencode_mem::config::hash16;
///
/// let hash = hash16(b"hello");
/// assert_eq!(hash, hash16(b"hello"));
/// assert_eq!(hash.len(), 16);
/// assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
/// assert_ne!(hash, hash16(b"world"));
/// ```
pub fn hash16(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    hex::encode(digest)[..16].to_string()
}

/// Known model presets and their vector dimensions.
///
/// This table must match the original plugin because dimensions are baked into
/// every stored vector. Unknown models fall back to 768 instead of failing, so
/// a new remote model remains usable even before this table is updated. Use the
/// exact model id (case-sensitive in the table).
///
/// # Examples
///
/// ```
/// use opencode_mem::config::dimensions_for_model;
///
/// assert_eq!(dimensions_for_model("Xenova/bge-m3"), 1024);
/// assert_eq!(dimensions_for_model("Xenova/all-MiniLM-L6-v2"), 384);
/// assert_eq!(dimensions_for_model("text-embedding-3-small"), 1536);
/// assert_eq!(dimensions_for_model("text-embedding-3-large"), 3072);
/// assert_eq!(dimensions_for_model("some-new-model"), 768);
/// ```
pub fn dimensions_for_model(model: &str) -> usize {
    match model {
        "Xenova/nomic-embed-text-v1"
        | "Xenova/nomic-embed-text-v1-unsupervised"
        | "Xenova/nomic-embed-text-v1-ablated"
        | "Xenova/jina-embeddings-v2-base-en"
        | "Xenova/jina-embeddings-v2-base-zh"
        | "Xenova/jina-embeddings-v2-base-de"
        | "Xenova/all-mpnet-base-v2"
        | "Xenova/bge-base-en-v1.5"
        | "intfloat/multilingual-e5-base"
        | "text-embedding-004"
        | "text-multilingual-embedding-002" => 768,
        "Xenova/jina-embeddings-v2-small-en" | "voyage-3-lite" => {
            512
        }
        "Xenova/all-MiniLM-L6-v2"
        | "Xenova/all-MiniLM-L12-v2"
        | "Xenova/bge-small-en-v1.5"
        | "Xenova/gte-small"
        | "Xenova/GIST-small-Embedding-v0"
        | "embed-english-light-v3.0"
        | "embed-multilingual-light-v3.0" => 384,
        "Xenova/bge-m3"
        | "intfloat/multilingual-e5-large"
        | "intfloat/e5-large-v2"
        | "onnx-community/Qwen3-Embedding-0.6B-ONNX"
        | "embed-english-v3.0"
        | "embed-multilingual-v3.0"
        | "voyage-3"
        | "voyage-code-3" => 1024,
        "text-embedding-3-small"
        | "Xenova/text-embedding-ada-002"
        | "text-embedding-ada-002" => 1536,
        "text-embedding-3-large" => 3072,
        _ => 768,
    }
}

fn write_template(
    path: &Path,
    default_storage: &Path,
) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    let template = r#"// opencode-mem (Rust console edition)
// Docs: https://github.com/tickernelz/opencode-mem
{
  "storagePath": "__STORAGE_PATH__",

  // Remote embeddings: setting the URL switches to remote (key optional for
  // local servers). Otherwise the local/builtin model is used.
  // "embeddingApiUrl": "https://api.openai.com/v1",
  // "embeddingApiKey": "env://OPENAI_API_KEY",
  // "embeddingModel": "text-embedding-3-small",

  // Local ONNX embeddings are the default; the model downloads on first use.
  // "embeddingModel": "Xenova/nomic-embed-text-v1",
  // Offline lexical fallback (no model download): "builtin/hash".

  // Optional model tuning.
  // "embeddingPooling": "mean",   // mean | cls | last_token
  // "embeddingDtype": "q8",

  // Auto-capture / profile / dreaming need an OpenAI-compatible chat endpoint.
  // "memoryApiUrl": "https://api.openai.com/v1",
  // "memoryApiKey": "env://OPENAI_API_KEY",
  // "memoryModel": "gpt-4o-mini",

  "similarityThreshold": 0.6,
  "maxMemories": 10,
  "autoCleanupRetentionDays": 30
}
"#;
    let storage = default_storage
        .to_string_lossy()
        .replace('\\', "\\\\");
    let template = template.replace("__STORAGE_PATH__", &storage);
    fs::write(path, template).map_err(|error| {
        crate::error::app(
            crate::error::ErrorKind::Config,
            format!("write template {}: {error}", path.display()),
        )
    })
}

/// Human-readable configuration summary used by `config show`.
pub fn config_summary(loaded: &LoadedConfig) -> String {
    let c = &loaded.config;
    let paths = &c.paths;
    let source = loaded
        .source
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "(defaults; template created)".into());
    let mut text = format!(
        "config: {source}\nconfig dir: {}\nstorage: {}\ncache: {}\nbackend: {}\n",
        paths.config_dir.display(),
        c.storage_path,
        c.cache_dir().display(),
        c.memory_backend,
    );
    if let Some(markdown) = &c.markdown_path {
        text.push_str(&format!("markdown: {markdown}\n"));
    }
    text.push_str(&format!(
        "databases: {} | {} | {}\n",
        paths.metadata_db, paths.profiles_db, paths.prompts_db
    ));
    text.push_str(&format!(
        "shard dirs: {}/ | {}/\nproject marker: {}\n",
        paths.users_dir, paths.projects_dir, paths.project_marker
    ));
    text.push_str(&format!(
        "embedding: {} ({} dims, {})\nllm: {}\nscope: {}\n",
        c.embedding_model,
        c.dimensions(),
        if c.embedding_remote() {
            "remote"
        } else if c.embedding_builtin() {
            "builtin lexical"
        } else {
            "local ONNX"
        },
        if c.llm_configured() {
            c.memory_model.as_deref().unwrap_or("?")
        } else {
            "not configured"
        },
        c.default_scope()
    ));
    text
}

/// Create the storage root's `users/` and `projects/` directories.
///
/// Called before every command and by `init`; cheap enough that it is not
/// cached. It never deletes anything, so pointing `storagePath` at an existing
/// directory keeps unrelated files untouched.
///
/// # Examples
///
/// ```no_run
/// use opencode_mem::config::{Config, ensure_storage};
///
/// # fn main() -> anyhow::Result<()> {
/// let config = Config::default();
/// ensure_storage(&config)?;
/// # Ok(())
/// # }
/// ```
pub fn ensure_storage(config: &Config) -> Result<()> {
    let root = config.storage_dir();
    if root.as_os_str().is_empty() {
        return crate::error::bail_config("storagePath is empty");
    }
    for directory in [
        config.paths.users_path(&root),
        config.paths.projects_path(&root),
    ] {
        fs::create_dir_all(&directory).map_err(|error| {
            crate::error::app(
                crate::error::ErrorKind::Storage,
                format!("create {}: {error}", directory.display()),
            )
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn home() -> PathBuf {
        PathBuf::from("/home/tester")
    }

    #[test]
    fn hash16_is_short_and_deterministic() {
        let first = hash16(b"hello");
        assert_eq!(first, hash16(b"hello"));
        assert_ne!(first, hash16(b"world"));
        assert_eq!(first.len(), 16);
        assert!(
            first
                .chars()
                .all(|c| c.is_ascii_hexdigit())
        );
    }

    #[test]
    fn dimensions_for_known_models() {
        assert_eq!(dimensions_for_model("Xenova/bge-m3"), 1024);
        assert_eq!(
            dimensions_for_model("Xenova/all-MiniLM-L6-v2"),
            384
        );
        assert_eq!(
            dimensions_for_model("text-embedding-3-small"),
            1536
        );
        assert_eq!(
            dimensions_for_model("text-embedding-3-large"),
            3072
        );
        assert_eq!(dimensions_for_model("totally-unknown"), 768);
    }

    #[test]
    fn model_presets_match_model_families() {
        assert_eq!(
            embedding_preset("Xenova/bge-m3")
                .unwrap()
                .pooling,
            "cls"
        );
        assert_eq!(
            embedding_preset("intfloat/multilingual-e5-base")
                .unwrap()
                .query_prefix,
            Some("query: ")
        );
        assert_eq!(
            embedding_preset(
                "onnx-community/Qwen3-Embedding-0.6B-ONNX"
            )
            .unwrap()
            .pooling,
            "last_token"
        );
        assert!(embedding_preset("unknown-model").is_none());
    }

    #[test]
    fn embedding_model_environment_override_wins_unless_blank() {
        let mut config = Config::default();
        let original = config.embedding_model.clone();
        apply_embedding_model_override(
            &mut config,
            Some("  builtin/hash  ".into()),
        );
        assert_eq!(config.embedding_model, "builtin/hash");

        apply_embedding_model_override(
            &mut config,
            Some("   ".into()),
        );
        assert_eq!(config.embedding_model, "builtin/hash");

        apply_embedding_model_override(&mut config, None);
        assert_eq!(config.embedding_model, "builtin/hash");

        // Blank values must not erase a model configured elsewhere.
        config.embedding_model = original;
        apply_embedding_model_override(
            &mut config,
            Some(String::new()),
        );
        assert_eq!(
            config.embedding_model,
            Config::default().embedding_model
        );
    }

    #[test]
    fn pooling_prefers_explicit_config() {
        let mut config = Config {
            embedding_model: "Xenova/bge-m3".into(),
            ..Config::default()
        };
        assert_eq!(config.pooling(), "cls");
        config.embedding_pooling = Some("mean".into());
        assert_eq!(config.pooling(), "mean");
    }

    #[test]
    fn fingerprint_has_seven_nul_separated_fields() {
        let config = Config::default();
        let fingerprint = config.embedding_fingerprint();
        let fields: Vec<&str> = fingerprint.split('\0').collect();
        assert_eq!(fields.len(), 7);
        assert_eq!(fields[0], config.embedding_model);
        assert_eq!(fields[6], config.dimensions().to_string());
    }

    #[test]
    fn dimensions_override_is_honored_and_bounded() {
        let mut config = Config {
            embedding_dimensions: Some(123),
            ..Config::default()
        };
        assert_eq!(config.dimensions(), 123);
        config.embedding_dimensions = Some(0);
        assert_ne!(config.dimensions(), 0);
    }

    #[test]
    fn default_scope_normalizes_unknown_values() {
        let mut config = Config {
            memory: MemoryConfig {
                default_scope: "all-projects".into(),
            },
            ..Config::default()
        };
        assert_eq!(config.default_scope(), "all-projects");
        config.memory.default_scope = "whatever".into();
        assert_eq!(config.default_scope(), "project");
    }

    #[test]
    fn markdown_backend_detection_is_case_insensitive() {
        let config = Config {
            memory_backend: "Markdown".into(),
            ..Config::default()
        };
        assert!(config.is_markdown_backend());
    }

    #[test]
    fn empty_option_values_become_none() {
        assert_eq!(non_empty(Some("  ".into())), None);
        assert_eq!(non_empty(None), None);
        assert_eq!(
            non_empty(Some("value".into())),
            Some("value".into())
        );
    }

    #[test]
    fn literal_secret_is_returned_verbatim() {
        let secret =
            resolve_secret_with(Some(" plain "), &home(), |_| None)
                .unwrap();
        assert_eq!(secret, Some("plain".into()));
    }

    #[test]
    fn env_secret_uses_the_lookup() {
        let secret = resolve_secret_with(
            Some("env://MY_KEY"),
            &home(),
            |name| (name == "MY_KEY").then(|| "value".into()),
        )
        .unwrap();
        assert_eq!(secret, Some("value".into()));
    }

    #[test]
    fn missing_env_secret_is_none() {
        let secret = resolve_secret_with(
            Some("env://MISSING"),
            &home(),
            |_| None,
        )
        .unwrap();
        assert_eq!(secret, None);
    }

    #[test]
    fn empty_secret_is_none() {
        assert_eq!(
            resolve_secret_with(Some("   "), &home(), |_| None)
                .unwrap(),
            None
        );
    }

    #[test]
    fn file_secret_is_trimmed() {
        let path = std::env::temp_dir().join(format!(
            "opencode-mem-secret-{}-{}.txt",
            std::process::id(),
            crate::store::now_ms()
        ));
        fs::write(&path, "s3cr3t\n").unwrap();
        let uri = format!("file://{}", path.display());
        let secret =
            resolve_secret_with(Some(&uri), &home(), |_| None)
                .unwrap();
        assert_eq!(secret, Some("s3cr3t".into()));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn markdown_backend_requires_a_vault() {
        let mut config = Config {
            memory_backend: "markdown".into(),
            markdown_path: None,
            ..Config::default()
        };
        let error = config
            .resolve_paths(false, &home())
            .unwrap_err();
        assert_eq!(
            crate::error::classify(&error),
            crate::error::ErrorKind::Config
        );
    }
}
