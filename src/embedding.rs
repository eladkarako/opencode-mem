//! Embedding backends: OpenAI-compatible HTTP API or a local ONNX model
//! (fastembed). Remote calls are fanned out across the rayon pool.
//!
//! # Backend selection
//!
//! The backend is derived from config, in this order:
//!
//! 1. `builtin/hash` (or `builtin`, `hash`, `feature-hash`) → the deterministic
//!    offline embedder. No network, no model download, lexical quality only.
//! 2. `embeddingApiUrl` set → OpenAI-compatible `/embeddings` endpoint. The API
//!    key is optional so local servers (llama.cpp, Ollama, LM Studio, vLLM)
//!    work without one.
//! 3. otherwise → local ONNX via `fastembed`, if the `local-embedding` feature
//!    is compiled in. This is the default build.
//!
//! # Threading
//!
//! * Remote requests use `par_iter`, so a batch of 32 texts issues up to N
//!   concurrent HTTP requests (N = rayon threads).
//! * Local inference holds one `TextEmbedding` behind a `Mutex`. ONNX Runtime
//!   already uses an internal thread pool, so running several sessions in
//!   parallel would oversubscribe the CPU and multiply memory use.
//! * The model is loaded lazily on the first embedding call, not at startup, so
//!   `list`, `stats` and even `add` with a warm store stay fast.
//!
//! # Dimension checks
//!
//! Every vector is validated against [`crate::config::Config::dimensions`]
//! before it is stored or compared. A mismatch is a validation error (exit 7),
//! not silent corruption: it almost always means `embeddingModel` was changed
//! without re-embedding the existing shards.

use crate::config::Config;
use anyhow::{Context, Result, anyhow};
use parking_lot::Mutex;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedTask {
    Query,
    Document,
}

impl EmbedTask {
    /// Task prefix for this role, e.g. `search_query: ` for Nomic queries.
    ///
    /// The prefix is *not* added when the text already starts with it, so
    /// callers may pre-prefix text without producing `search_query: search_query:`.
    fn prefix(
        self,
        config: &Config,
    ) -> String {
        match self {
            EmbedTask::Query => config.query_prefix(),
            EmbedTask::Document => config.document_prefix(),
        }
    }
}

pub struct Embedder {
    config: Config,
    client: reqwest::blocking::Client,
    /// Small result cache; see [`Embedder::embed`].
    cache: Mutex<HashMap<String, Vec<f32>>>,
    /// Lazily initialized local model. `None` until the first local embedding.
    #[cfg(feature = "local-embedding")]
    local: Mutex<Option<fastembed::TextEmbedding>>,
}

#[derive(Serialize)]
struct EmbeddingRequest<'a> {
    model: &'a str,
    input: &'a [String],
}

#[derive(Deserialize)]
struct EmbeddingResponse {
    #[serde(default)]
    data: Option<Vec<EmbeddingItem>>,
    #[serde(default)]
    embeddings: Option<Vec<Vec<f32>>>,
}

#[derive(Deserialize)]
struct EmbeddingItem {
    #[serde(default)]
    embedding: Vec<f32>,
}

impl Embedder {
    pub fn new(config: &Config) -> Result<Self> {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .user_agent(format!(
                "opencode-mem-rust/{}",
                env!("CARGO_PKG_VERSION")
            ))
            .build()
            .context("build HTTP client")?;
        Ok(Self {
            config: config.clone(),
            client,
            cache: Mutex::new(HashMap::new()),
            #[cfg(feature = "local-embedding")]
            local: Mutex::new(None),
        })
    }

    /// Load the local model (if any) before the first real request.
    ///
    /// `migrate --reembed` and `doctor` call this so download/progress output
    /// happens before the long loop. Every other command relies on the lazy
    /// load inside [`Embedder::embed_batch`].
    pub fn warmup(&self) -> Result<()> {
        if self.config.embedding_remote() || self.uses_builtin() {
            return Ok(());
        }
        #[cfg(feature = "local-embedding")]
        {
            self.ensure_local()?;
            Ok(())
        }
        #[cfg(not(feature = "local-embedding"))]
        {
            return crate::error::bail_config(
                "no embedding backend: set embeddingApiUrl + embeddingApiKey, or rebuild with the `local-embedding` feature",
            );
        }
    }

    pub fn dimensions(&self) -> usize {
        self.config.dimensions()
    }

    /// Embed one text, with a small in-process cache.
    ///
    /// The cache is keyed by `(task, prepared text)` and holds at most 256
    /// vectors. It exists because a single search embeds the query, then the
    /// same query again for each shard/tag pass; it is cleared wholesale rather
    /// than evicted so memory stays bounded without an LRU dependency.
    pub fn embed(
        &self,
        text: &str,
        task: EmbedTask,
    ) -> Result<Vec<f32>> {
        let prefix = task.prefix(&self.config);
        let prepared =
            if prefix.is_empty() || text.starts_with(&prefix) {
                text.to_string()
            } else {
                format!("{prefix}{text}")
            };
        let cache_key = format!("{task:?}\u{0}{prepared}");
        if let Some(hit) = self.cache.lock().get(&cache_key) {
            return Ok(hit.clone());
        }
        let mut vectors = self.embed_batch(&[prepared], task)?;
        let vector = vectors.pop().ok_or_else(|| {
            anyhow!("embedding backend returned no vector")
        })?;
        self.validate_dimensions(&vector)?;
        let mut cache = self.cache.lock();
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(cache_key, vector.clone());
        Ok(vector)
    }

    /// Embed a batch. Remote requests run in parallel; local inference keeps one
    /// ONNX session (ONNX Runtime already threads internally) behind a mutex.
    pub fn embed_batch(
        &self,
        texts: &[String],
        task: EmbedTask,
    ) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        if self.uses_builtin() {
            let dimensions = self.config.dimensions();
            let prepared: Vec<String> = texts
                .iter()
                .map(|text| {
                    let prefix = task.prefix(&self.config);
                    if prefix.is_empty() || text.starts_with(&prefix)
                    {
                        text.clone()
                    } else {
                        format!("{prefix}{text}")
                    }
                })
                .collect();
            let vectors: Vec<Vec<f32>> = prepared
                .par_iter()
                .map(|text| hash_embedding(text, dimensions))
                .collect();
            for vector in &vectors {
                self.validate_dimensions(vector)?;
            }
            return Ok(vectors);
        }
        if self.config.embedding_remote() {
            let results: Vec<Result<Vec<f32>>> = texts
                .par_iter()
                .map(|text| {
                    let prefix = task.prefix(&self.config);
                    let prepared = if prefix.is_empty()
                        || text.starts_with(&prefix)
                    {
                        text.clone()
                    } else {
                        format!("{prefix}{text}")
                    };
                    self.fetch_remote(&prepared)
                })
                .collect();
            let mut output = Vec::with_capacity(results.len());
            for result in results {
                let vector = result?;
                self.validate_dimensions(&vector)?;
                output.push(vector);
            }
            Ok(output)
        } else {
            #[cfg(feature = "local-embedding")]
            {
                let _ = task;
                let prepared: Vec<String> = texts
                    .iter()
                    .map(|text| {
                        // Local models get the same task prefixes as remote ones.
                        let prefix = task.prefix(&self.config);
                        if prefix.is_empty()
                            || text.starts_with(&prefix)
                        {
                            text.clone()
                        } else {
                            format!("{prefix}{text}")
                        }
                    })
                    .collect();
                // The model can be initialized by `warmup`, but most commands
                // never call it explicitly, so make the first embedding request
                // load the model as well.
                self.ensure_local()?;
                let mut guard = self.local.lock();
                let model = guard.as_mut().ok_or_else(|| {
                    anyhow!(
                        "local embedding model is not initialized"
                    )
                })?;
                let vectors = model
                    .embed(prepared, Some(32))
                    .map_err(|error| {
                        anyhow!("local embedding failed: {error}")
                    })?;
                for vector in &vectors {
                    self.validate_dimensions(vector)?;
                }
                Ok(vectors)
            }
            #[cfg(not(feature = "local-embedding"))]
            {
                let _ = task;
                return crate::error::bail_config(
                    "no embedding backend: set embeddingApiUrl + embeddingApiKey, or rebuild with `local-embedding`",
                );
            }
        }
    }

    /// Check a vector against the configured dimension count.
    ///
    /// Kept separate from the backends so all three paths (builtin, remote,
    /// local) enforce the same rule and produce the same error message.
    fn validate_dimensions(
        &self,
        vector: &[f32],
    ) -> Result<()> {
        let expected = self.config.dimensions();
        if vector.len() != expected {
            return crate::error::bail_validation(format!(
                "embedding dimension mismatch: model returned {} values, config expects {}. Set embeddingDimensions to {} or re-embed the store.",
                vector.len(),
                expected,
                vector.len()
            ));
        }
        Ok(())
    }

    /// POST one text to an OpenAI-compatible endpoint with retries.
    ///
    /// * Up to three attempts, with 500/1000/1500 ms backoff. No jitter because
    ///   the batch itself is already parallel and jitter would only spread the
    ///   retries across more wall-clock time.
    /// * 4xx is not retried: a bad key or model will not fix itself.
    /// * Both the modern `data[].embedding` and the older `embeddings[][]`
    ///   response shapes are accepted, because local servers differ.
    fn fetch_remote(
        &self,
        text: &str,
    ) -> Result<Vec<f32>> {
        let base = self
            .config
            .embedding_api_url
            .as_deref()
            .ok_or_else(|| {
                anyhow!("embeddingApiUrl is not configured")
            })?;
        let key = self.config.embedding_api_key.as_deref();
        let url = endpoint(base, "embeddings");
        let input = text.to_string();
        let body = EmbeddingRequest {
            model: &self.config.embedding_model,
            input: std::slice::from_ref(&input),
        };
        let mut last_error = String::new();
        for attempt in 0..3 {
            let mut request = self.client.post(&url).json(&body);
            if let Some(key) =
                key.filter(|value| !value.trim().is_empty())
            {
                request = request.bearer_auth(key);
            }
            let response = request.send();
            match response {
                Ok(response) => {
                    let status = response.status();
                    if !status.is_success() {
                        let text =
                            response.text().unwrap_or_default();
                        last_error = format!(
                            "HTTP {status}: {}",
                            text.chars()
                                .take(400)
                                .collect::<String>()
                        );
                        if status.is_client_error() {
                            break;
                        }
                    } else {
                        let parsed: EmbeddingResponse = response
                            .json()
                            .context("decode embedding response")?;
                        if let Some(items) = parsed.data
                            && let Some(item) =
                                items.into_iter().next()
                            && !item.embedding.is_empty()
                        {
                            return Ok(item.embedding);
                        }
                        if let Some(mut vectors) = parsed.embeddings
                            && let Some(vector) =
                                vectors.drain(..).next()
                        {
                            return Ok(vector);
                        }
                        last_error =
                            "embedding response had no vector"
                                .into();
                    }
                }
                Err(error) => {
                    last_error = error.to_string();
                }
            }
            std::thread::sleep(Duration::from_millis(
                500 * (attempt + 1) as u64,
            ));
        }
        crate::error::bail_network(format!(
            "embedding request failed: {last_error}"
        ))
    }

    /// Offline deterministic feature-hashing embedder. Quality is lexical rather
    /// than semantic, but it keeps the console usable without network access.
    fn uses_builtin(&self) -> bool {
        self.config.embedding_builtin()
    }

    #[cfg(feature = "local-embedding")]
    fn ensure_local(&self) -> Result<()> {
        let mut guard = self.local.lock();
        if guard.is_some() {
            return Ok(());
        }
        std::fs::create_dir_all(self.config.cache_dir()).ok();
        let model = local_model(&self.config.embedding_model)?;
        let options = fastembed::TextInitOptions::new(model)
            .with_cache_dir(self.config.cache_dir())
            .with_show_download_progress(true);
        let session = fastembed::TextEmbedding::try_new(options)
            .map_err(|error| {
                anyhow!("load local embedding model: {error}")
            })?;
        *guard = Some(session);
        Ok(())
    }
}

/// Deterministic feature hashing ("hashing trick") embedder.
///
/// This is the offline fallback. It maps tokens and bigrams into a fixed-size
/// vector using SHA-256:
///
/// * the first 8 digest bytes choose a bucket (index modulo dimensions);
/// * one later bit chooses the sign, so collisions cancel on average;
/// * bigrams get half weight (0.5) to add a little word-order signal;
/// * the result is L2-normalized, and a degenerate all-zero vector is replaced
///   by a single `1.0` so cosine similarity never divides by zero.
///
/// It is *not* semantic: `car` and `automobile` are unrelated vectors. It is
/// stable across machines, platforms and program versions, which makes it
/// useful for tests and for environments that must never download a model.
fn hash_embedding(
    text: &str,
    dimensions: usize,
) -> Vec<f32> {
    let mut vector = vec![0.0f32; dimensions];
    let tokens = hash_tokens(text);
    let mut previous: Option<&str> = None;
    for token in tokens.iter() {
        add_hashed(&mut vector, token.as_str(), 1.0);
        if let Some(previous) = previous {
            let bigram = format!("{previous} {token}");
            add_hashed(&mut vector, &bigram, 0.5);
        }
        previous = Some(token.as_str());
    }
    let norm = vector
        .iter()
        .map(|value| value * value)
        .sum::<f32>()
        .sqrt();
    if norm > 0.0 {
        for value in &mut vector {
            *value /= norm;
        }
    } else {
        vector[0] = 1.0;
    }
    // Guard against a degenerate all-zero hash collision.
    if !vector
        .iter()
        .any(|value| value.abs() > f32::EPSILON)
    {
        vector[0] = 1.0;
    }
    vector
}

fn add_hashed(
    vector: &mut [f32],
    token: &str,
    weight: f32,
) {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(token.as_bytes());
    let index = u64::from_le_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4],
        digest[5], digest[6], digest[7],
    ]) as usize
        % vector.len();
    let sign = if digest[8] & 1 == 0 { 1.0 } else { -1.0 };
    vector[index] += weight * sign;
}

/// Split text into lowercase alphanumeric/underscore tokens for hashing.
///
/// Deliberately crude: no stemming, no stop-word removal, and CJK text becomes
/// a stream of single-character tokens. The goal is determinism, not quality.
fn hash_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let flush = |tokens: &mut Vec<String>, current: &mut String| {
        if !current.is_empty() {
            tokens.push(std::mem::take(current));
        }
    };
    for character in text
        .chars()
        .flat_map(char::to_lowercase)
    {
        if character.is_alphanumeric() || character == '_' {
            current.push(character);
        } else {
            flush(&mut tokens, &mut current);
        }
    }
    flush(&mut tokens, &mut current);
    tokens
}

/// Join a base URL and an endpoint suffix without double slashes.
///
/// `http://host/v1` + `embeddings` → `http://host/v1/embeddings`, while a base
/// that already ends in `embeddings` is left alone so users can paste either
/// the API root or the full endpoint.
fn endpoint(
    base: &str,
    suffix: &str,
) -> String {
    let trimmed = base.trim_end_matches('/');
    if trimmed.ends_with(suffix) {
        trimmed.to_string()
    } else {
        format!("{trimmed}/{suffix}")
    }
}

/// Map a configured model id to a fastembed model enum.
///
/// The original plugin lets users write Hugging Face ids (`Xenova/...`,
/// `sentence-transformers/...`). fastembed has a closed enum, so the prefix is
/// stripped and the remainder matched case-insensitively. `bge-base-zh-v1.5`
/// intentionally maps to `BGESmallZHV15` — that mirrors fastembed's naming and
/// the original plugin's preset, not a typo.
#[cfg(feature = "local-embedding")]
fn local_model(name: &str) -> Result<fastembed::EmbeddingModel> {
    use fastembed::EmbeddingModel;
    let normalized = name
        .trim()
        .trim_start_matches("Xenova/")
        .trim_start_matches("sentence-transformers/")
        .to_ascii_lowercase();
    let model = match normalized.as_str() {
        "nomic-embed-text-v1" | "nomic-ai/nomic-embed-text-v1" => {
            EmbeddingModel::NomicEmbedTextV1
        }
        "nomic-embed-text-v1.5"
        | "nomic-ai/nomic-embed-text-v1.5" => {
            EmbeddingModel::NomicEmbedTextV15
        }
        "all-minilm-l6-v2" => EmbeddingModel::AllMiniLML6V2,
        "all-minilm-l6-v2-q" => EmbeddingModel::AllMiniLML6V2Q,
        "all-minilm-l12-v2" => EmbeddingModel::AllMiniLML12V2,
        "all-mpnet-base-v2" => EmbeddingModel::AllMpnetBaseV2,
        "bge-base-en-v1.5" => EmbeddingModel::BGEBaseENV15,
        "bge-small-en-v1.5" => EmbeddingModel::BGESmallENV15,
        "bge-base-zh-v1.5" => EmbeddingModel::BGESmallZHV15,
        "jina-embeddings-v2-base-en" => {
            EmbeddingModel::JinaEmbeddingsV2BaseEN
        }
        "jina-embeddings-v2-base-code" => {
            EmbeddingModel::JinaEmbeddingsV2BaseCode
        }
        "multilingual-e5-small" => {
            EmbeddingModel::MultilingualE5Small
        }
        "multilingual-e5-base" => EmbeddingModel::MultilingualE5Base,
        "multilingual-e5-large" => {
            EmbeddingModel::MultilingualE5Large
        }
        "mxbai-embed-large-v1" => EmbeddingModel::MxbaiEmbedLargeV1,
        "snowflake-arctic-embed-s" => {
            EmbeddingModel::SnowflakeArcticEmbedS
        }
        "snowflake-arctic-embed-m" => {
            EmbeddingModel::SnowflakeArcticEmbedM
        }
        "snowflake-arctic-embed-l" => {
            EmbeddingModel::SnowflakeArcticEmbedL
        }
        other => {
            return crate::error::bail_validation(format!(
                "local model `{other}` is not mapped by this build; use `embeddingApiUrl`/`embeddingApiKey`, or one of the mapped Xenova models"
            ));
        }
    };
    Ok(model)
}

#[cfg(feature = "local-embedding")]
pub fn supported_local_models() -> &'static [&'static str] {
    &[
        "Xenova/nomic-embed-text-v1",
        "Xenova/nomic-embed-text-v1.5",
        "Xenova/all-MiniLM-L6-v2",
        "Xenova/all-MiniLM-L12-v2",
        "Xenova/all-mpnet-base-v2",
        "Xenova/bge-base-en-v1.5",
        "Xenova/bge-small-en-v1.5",
        "Xenova/jina-embeddings-v2-base-en",
        "Xenova/jina-embeddings-v2-base-code",
        "intfloat/multilingual-e5-small",
        "intfloat/multilingual-e5-base",
        "intfloat/multilingual-e5-large",
        "mixedbread-ai/mxbai-embed-large-v1",
        "snowflake/snowflake-arctic-embed-s",
        "snowflake/snowflake-arctic-embed-m",
        "snowflake/snowflake-arctic-embed-l",
    ]
}
