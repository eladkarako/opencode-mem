//! Small OpenAI-compatible / Anthropic chat client used for capture, profile
//! learning and dreaming. No SDK: a couple of JSON shapes are all we need.
//!
//! # Provider selection
//!
//! `memoryProvider` chooses a preset (URL, model and the environment variable
//! that holds the key). An explicit `memoryApiUrl`/`memoryModel`/`memoryApiKey`
//! always wins. Providers containing `anthropic` or `minimax` speak the
//! Anthropic Messages API; everything else speaks OpenAI Chat Completions.
//!
//! # Absence is not failure
//!
//! [`Llm::from_config`] returns `Ok(None)` when no URL or model is configured.
//! Commands that can work without an LLM (`dream` without `--apply`, `capture
//! --dry-run`) proceed; commands that cannot return a config error with a hint.
//!
//! # Robustness
//!
//! * Timeouts are clamped to 10 s–10 min so a config typo cannot hang forever.
//! * `extract_json` tolerates Markdown code fences and leading prose, because
//!   models routinely wrap JSON despite instructions.
//! * Extra request parameters (`memoryExtraParams`) are merged last, so users
//!   can set vendor-specific fields without a rebuild.
//!
//! # Examples
//!
//! ```no_run
//! use opencode_mem::config::Config;
//! use opencode_mem::llm::Llm;
//!
//! # fn main() -> anyhow::Result<()> {
//! let config = Config::default();
//! if let Some(llm) = Llm::from_config(&config)? {
//!     println!("using model {}", llm.model());
//! }
//! # Ok(())
//! # }
//! ```

use crate::config::Config;
use anyhow::{Context, Result, anyhow};
use reqwest::blocking::Client;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    OpenAi,
    Anthropic,
}

pub struct Llm {
    client: Client,
    kind: Kind,
    url: String,
    key: String,
    model: String,
    temperature: Option<f32>,
    extra: serde_json::Map<String, Value>,
}

#[derive(Serialize)]
struct Message<'a> {
    role: &'a str,
    content: &'a str,
}

impl Llm {
    /// Build a client from config, or `None` when no LLM is configured.
    ///
    /// The key is optional for local OpenAI-compatible servers. If a provider
    /// preset names an environment variable and it is unset, the client is still
    /// constructed with an empty key; the server's 401 is reported as a network
    /// error with the response body, which is clearer than guessing.
    pub fn from_config(config: &Config) -> Result<Option<Self>> {
        let provider = config
            .memory_provider
            .to_ascii_lowercase();
        let preset = preset(&provider);
        let url = config
            .memory_api_url
            .clone()
            .or_else(|| preset.map(|p| p.0.to_string()));
        let model = config
            .memory_model
            .clone()
            .or_else(|| preset.map(|p| p.1.to_string()));
        let key = config
            .memory_api_key
            .clone()
            .or_else(|| {
                preset
                    .and_then(|p| std::env::var(p.2).ok())
                    .filter(|v| !v.is_empty())
            })
            .unwrap_or_default();
        let (Some(url), Some(model)) = (url, model) else {
            return Ok(None);
        };
        let kind = if provider.contains("anthropic")
            || provider.contains("minimax")
        {
            Kind::Anthropic
        } else {
            Kind::OpenAi
        };
        let timeout = config
            .opencode_timeout_ms
            .clamp(10_000, 600_000);
        let client = Client::builder()
            .timeout(Duration::from_millis(timeout))
            .connect_timeout(Duration::from_secs(15))
            .user_agent(format!(
                "opencode-mem-rust/{}",
                env!("CARGO_PKG_VERSION")
            ))
            .build()
            .context("build LLM HTTP client")?;
        Ok(Some(Self {
            client,
            kind,
            url,
            key,
            model,
            temperature: config.memory_temperature,
            extra: config.memory_extra_params.clone(),
        }))
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    /// Send a system+user pair and return the raw text.
    pub fn complete_text(
        &self,
        system: &str,
        user: &str,
    ) -> Result<String> {
        match self.kind {
            Kind::OpenAi => self.openai(system, user, false),
            Kind::Anthropic => self.anthropic(system, user),
        }
    }

    /// Send a system+user pair and deserialize the first JSON value in the reply.
    ///
    /// Equivalent to `complete_text` followed by [`extract_json`], but reports a
    /// validation error that includes a short preview of the reply when no JSON
    /// can be found.
    pub fn complete_json<T: DeserializeOwned>(
        &self,
        system: &str,
        user: &str,
    ) -> Result<T> {
        let text = match self.kind {
            Kind::OpenAi => self.openai(system, user, true)?,
            Kind::Anthropic => self.anthropic(system, user)?,
        };
        let value = extract_json(&text).ok_or_else(|| {
            anyhow!(
                "model did not return a JSON object: {}",
                preview(&text)
            )
        })?;
        serde_json::from_value(value).context("decode model JSON")
    }

    fn openai(
        &self,
        system: &str,
        user: &str,
        wants_json: bool,
    ) -> Result<String> {
        let url = endpoint(&self.url, "chat/completions");
        let messages = [
            Message {
                role: "system",
                content: system,
            },
            Message {
                role: "user",
                content: user,
            },
        ];
        let mut last = String::new();
        let mut json_mode = wants_json;
        for attempt in 0..3 {
            let mut body = json!({
                "model": self.model,
                "messages": messages,
            });
            if let Some(temperature) = self.temperature {
                body["temperature"] = json!(temperature);
            }
            if json_mode {
                body["response_format"] =
                    json!({"type": "json_object"});
            }
            if let Some(object) = body.as_object_mut() {
                for (key, value) in &self.extra {
                    object.insert(key.clone(), value.clone());
                }
            }
            let mut request = self.client.post(&url).json(&body);
            if !self.key.trim().is_empty() {
                request = request.bearer_auth(&self.key);
            }
            let response = request.send();
            match response {
                Ok(response) => {
                    let status = response.status();
                    if !status.is_success() {
                        let text =
                            response.text().unwrap_or_default();
                        last = format!(
                            "HTTP {status}: {}",
                            preview(&text)
                        );
                        if status.as_u16() == 400 && json_mode {
                            // Some compatible gateways reject response_format.
                            json_mode = false;
                            continue;
                        }
                        if status.is_client_error() {
                            break;
                        }
                    } else {
                        let parsed: Value = response
                            .json()
                            .context("decode chat response")?;
                        if let Some(text) = openai_text(&parsed) {
                            return Ok(text);
                        }
                        last =
                            "response contained no assistant text"
                                .into();
                    }
                }
                Err(error) => last = error.to_string(),
            }
            std::thread::sleep(Duration::from_millis(
                750 * (attempt + 1) as u64,
            ));
        }
        crate::error::bail_network(format!(
            "LLM request failed: {last}"
        ))
    }

    fn anthropic(
        &self,
        system: &str,
        user: &str,
    ) -> Result<String> {
        let url = endpoint(&self.url, "messages");
        let mut body = json!({
            "model": self.model,
            "max_tokens": 4096,
            "system": system,
            "messages": [{"role": "user", "content": user}],
        });
        if let Some(temperature) = self.temperature {
            body["temperature"] = json!(temperature);
        }
        if let Some(object) = body.as_object_mut() {
            for (key, value) in &self.extra {
                object.insert(key.clone(), value.clone());
            }
        }
        let mut last = String::new();
        for attempt in 0..3 {
            let mut request = self
                .client
                .post(&url)
                .header("anthropic-version", "2023-06-01")
                .json(&body);
            if !self.key.trim().is_empty() {
                request = request.header("x-api-key", &self.key);
            }
            let response = request.send();
            match response {
                Ok(response) => {
                    let status = response.status();
                    if !status.is_success() {
                        let text =
                            response.text().unwrap_or_default();
                        last = format!(
                            "HTTP {status}: {}",
                            preview(&text)
                        );
                        if status.is_client_error() {
                            break;
                        }
                    } else {
                        let parsed: Value = response
                            .json()
                            .context("decode Anthropic response")?;
                        if let Some(text) = anthropic_text(&parsed) {
                            return Ok(text);
                        }
                        last =
                            "response contained no assistant text"
                                .into();
                    }
                }
                Err(error) => last = error.to_string(),
            }
            std::thread::sleep(Duration::from_millis(
                750 * (attempt + 1) as u64,
            ));
        }
        crate::error::bail_network(format!(
            "LLM request failed: {last}"
        ))
    }
}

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

fn openai_text(value: &Value) -> Option<String> {
    let choice = value
        .get("choices")?
        .as_array()?
        .first()?;
    if let Some(text) = choice
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        && !text.trim().is_empty()
    {
        return Some(text.to_string());
    }
    if let Some(content) = choice
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_array())
    {
        let joined: String = content
            .iter()
            .filter_map(|part| {
                part.get("text")
                    .and_then(|t| t.as_str())
            })
            .collect();
        if !joined.trim().is_empty() {
            return Some(joined);
        }
    }
    let arguments = choice
        .get("message")
        .and_then(|m| m.get("tool_calls"))
        .and_then(|c| c.as_array())
        .and_then(|calls| calls.first())
        .and_then(|call| call.get("function"))
        .and_then(|f| f.get("arguments"))
        .and_then(|a| a.as_str())?;
    Some(arguments.to_string())
}

fn anthropic_text(value: &Value) -> Option<String> {
    let parts = value.get("content")?.as_array()?;
    let joined: String = parts
        .iter()
        .filter_map(|part| {
            part.get("text")
                .and_then(|t| t.as_str())
        })
        .collect();
    if joined.trim().is_empty() {
        None
    } else {
        Some(joined)
    }
}

/// Extract the first JSON value from a model reply.
///
/// Models wrap JSON in prose or fenced blocks. The strategy is ordered from
/// strictest to loosest: parse the whole reply, then a ```json / ``` fence, then
/// the substring from the first `{` to the last `}`. This deliberately does not
/// attempt to repair trailing commas or comments; the prompts ask for strict
/// JSON, and accepting malformed output would hide prompt regressions.
///
/// # Examples
///
/// ```
/// use opencode_mem::llm::extract_json;
///
/// assert_eq!(extract_json(r#"{"a":1}"#).unwrap()["a"], 1);
/// assert_eq!(
///     extract_json("Here you go:\n```json\n{\"a\":2}\n```\nthanks").unwrap()["a"],
///     2
/// );
/// assert_eq!(extract_json(" {\"a\":3} ").unwrap()["a"], 3);
/// assert!(extract_json("no json here").is_none());
/// ```
pub fn extract_json(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Some(value);
    }
    for fence in ["```json", "```JSON", "```"] {
        if let Some(start) = trimmed.find(fence) {
            let rest = &trimmed[start + fence.len()..];
            if let Some(end) = rest.find("```")
                && let Ok(value) =
                    serde_json::from_str::<Value>(rest[..end].trim())
            {
                return Some(value);
            }
        }
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str(&trimmed[start..=end]).ok()
}

fn preview(text: &str) -> String {
    text.chars().take(500).collect()
}

/// Known providers from the original plugin. (base URL, default model, env key)
fn preset(
    provider: &str
) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match provider {
        "orcarouter" => (
            "https://api.orcarouter.ai/v1",
            "orcarouter/auto",
            "ORCAROUTER_API_KEY",
        ),
        "atlas-cloud" => (
            "https://api.atlascloud.ai/v1",
            "deepseek-ai/deepseek-v4-pro",
            "ATLASCLOUD_API_KEY",
        ),
        "cheaper-inference" => (
            "https://api.cheaperinference.com/v1",
            "gpt-5.4-mini",
            "CHEAPER_INFERENCE_API_KEY",
        ),
        "api-route" => (
            "https://global.api-route.com/v1",
            "gpt-6.1-sol",
            "API_ROUTE_API_KEY",
        ),
        "runcrate" => (
            "https://api.runcrate.ai/v1",
            "deepseek-ai/DeepSeek-V4.1-Flash",
            "RUNCRATE_API_KEY",
        ),
        "cloudgpu" => (
            "https://cloudgpu.app/v1",
            "deepseek-v4.1-flash",
            "CLOUDGPU_API_KEY",
        ),
        "standardcompute" => (
            "https://api.stdcmpt.com/v1",
            "StandardCompute",
            "STANDARDCOMPUTE_API_KEY",
        ),
        "martllm" => (
            "https://api.martllm.com/v1",
            "deepseek/deepseek-v4-flash",
            "MARTLLM_API_KEY",
        ),
        "aigrow" => (
            "https://aigrow.gg/v1",
            "claude-haiku-5.5",
            "AIGROW_API_KEY",
        ),
        "teamorouter" => (
            "https://api.teamorouter.com/v1",
            "deepseek-v4-flash",
            "TEAMOROUTER_API_KEY",
        ),
        "onomeo" => (
            "https://onomeo.com/v1",
            "deepseek-v4.1-flash",
            "ONOMEO_API_KEY",
        ),
        "llmtr" => (
            "https://llmtr.com/v1",
            "qwen/qwen3.8-flash",
            "LLMTR_API_KEY",
        ),
        "minimax" => (
            "https://api.minimax.io",
            "MiniMax-M3.1-Flash",
            "MINIMAX_API_KEY",
        ),
        "anthropic" => (
            "https://api.anthropic.com/v1",
            "claude-3-5-haiku-20241022",
            "ANTHROPIC_API_KEY",
        ),
        _ => return None,
    })
}
