use super::*;
use crate::privacy::sanitize_json_value;
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProfileItem {
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub confidence: f32,
    #[serde(default)]
    pub frequency: u64,
    #[serde(default)]
    pub evidence: Vec<String>,
    #[serde(default)]
    pub last_seen: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowItem {
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub confidence: f32,
    #[serde(default)]
    pub frequency: u64,
    #[serde(default)]
    pub evidence: Vec<String>,
    #[serde(default)]
    pub last_seen: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LearningPath {
    #[serde(default)]
    pub topic: String,
    #[serde(default)]
    pub chain: Vec<String>,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProfileData {
    #[serde(default)]
    pub preferences: Vec<ProfileItem>,
    #[serde(default)]
    pub patterns: Vec<ProfileItem>,
    #[serde(default)]
    pub workflows: Vec<WorkflowItem>,
    #[serde(default, alias = "learning_paths")]
    pub learning_paths: Vec<LearningPath>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredProfile {
    pub id: String,
    pub user_id: String,
    pub display_name: String,
    pub user_name: String,
    pub user_email: String,
    pub data: Value,
    pub version: i64,
    pub created_at: i64,
    pub last_analyzed_at: i64,
    pub total_prompts_analyzed: i64,
}

/// Arguments for [`Store::profile_save`]. The saved profile always spans a
/// user identity, the validated profile JSON, and one changelog entry.
pub struct ProfileSaveInput<'a> {
    pub user_id: &'a str,
    pub display_name: &'a str,
    pub user_name: &'a str,
    pub user_email: &'a str,
    pub data: &'a Value,
    pub change_type: &'a str,
    pub change_summary: &'a str,
    pub analyzed_delta: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileChangelog {
    pub id: String,
    pub version: i64,
    pub change_type: String,
    pub change_summary: String,
    pub created_at: i64,
}

impl Store {
    pub fn profile_get(
        &self,
        user_id: &str,
    ) -> Result<Option<StoredProfile>> {
        let conn = schema::open_connection(&self.profile_path())?;
        let mut statement = conn.prepare(
            "SELECT id, user_id, display_name, user_name, user_email, profile_data,
                    version, created_at, last_analyzed_at, total_prompts_analyzed
             FROM user_profiles WHERE user_id=?1 AND is_active=1 ORDER BY version DESC LIMIT 1",
        )?;
        let profile = statement
            .query_row(params![user_id], |row| {
                Ok(StoredProfile {
                    id: row.get(0)?,
                    user_id: row.get(1)?,
                    display_name: row.get(2)?,
                    user_name: row.get(3)?,
                    user_email: row.get(4)?,
                    data: serde_json::from_str(
                        &row.get::<_, String>(5)?,
                    )
                    .unwrap_or(Value::Null),
                    version: row.get(6)?,
                    created_at: row.get(7)?,
                    last_analyzed_at: row.get(8)?,
                    total_prompts_analyzed: row.get(9)?,
                })
            })
            .optional()?;
        Ok(profile)
    }

    pub fn profile_save(
        &self,
        input: &ProfileSaveInput<'_>,
    ) -> Result<StoredProfile> {
        let ProfileSaveInput {
            user_id,
            display_name,
            user_name,
            user_email,
            data,
            change_type,
            change_summary,
            analyzed_delta,
        } = *input;
        let sanitized = sanitize_json_value(data);
        // Fail early on a structurally broken profile.
        serde_json::from_value::<ProfileData>(sanitized.clone())
            .map_err(|error| {
                anyhow::anyhow!("invalid profile data: {error}")
            })?;
        let now = now_ms();
        let existing = self.profile_get(user_id)?;
        let _guard = self.metadata_lock.lock();
        let conn = schema::open_connection(&self.profile_path())?;
        let profile = if let Some(existing) = existing {
            let version = existing.version + 1;
            conn.execute(
                "UPDATE user_profiles
                 SET display_name=?1, user_name=?2, user_email=?3, profile_data=?4,
                     version=?5, last_analyzed_at=?6,
                     total_prompts_analyzed=total_prompts_analyzed + ?7
                 WHERE user_id=?8",
                params![
                    display_name,
                    user_name,
                    user_email,
                    sanitized.to_string(),
                    version,
                    now,
                    analyzed_delta.max(0),
                    user_id
                ],
            )?;
            let id: String = conn.query_row(
                "SELECT id FROM user_profiles WHERE user_id=?1",
                params![user_id],
                |row| row.get(0),
            )?;
            conn.execute(
                "INSERT INTO user_profile_changelogs
                 (id, profile_id, version, change_type, change_summary, profile_data_snapshot, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    format!("chg_{now}_{}", crate::config::hash16(user_id.as_bytes())),
                    id,
                    version,
                    change_type,
                    change_summary,
                    sanitized.to_string(),
                    now
                ],
            )?;
            let retention: i64 = conn.query_row(
                "SELECT COUNT(*) FROM user_profile_changelogs WHERE profile_id=?1",
                params![id],
                |row| row.get(0),
            )?;
            if retention > 20 {
                conn.execute(
                    "DELETE FROM user_profile_changelogs WHERE profile_id=?1
                     AND id NOT IN (SELECT id FROM user_profile_changelogs WHERE profile_id=?1 ORDER BY version DESC LIMIT 20)",
                    params![id],
                )?;
            }
            StoredProfile {
                id,
                user_id: user_id.to_string(),
                display_name: display_name.to_string(),
                user_name: user_name.to_string(),
                user_email: user_email.to_string(),
                data: sanitized,
                version,
                created_at: existing.created_at,
                last_analyzed_at: now,
                total_prompts_analyzed: existing
                    .total_prompts_analyzed
                    + analyzed_delta.max(0),
            }
        } else {
            let id = format!(
                "profile_{now}_{}",
                crate::config::hash16(user_id.as_bytes())
            );
            conn.execute(
                "INSERT INTO user_profiles
                 (id, user_id, display_name, user_name, user_email, profile_data, version,
                  created_at, last_analyzed_at, total_prompts_analyzed, is_active)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?7, ?8, 1)",
                params![
                    id,
                    user_id,
                    display_name,
                    user_name,
                    user_email,
                    sanitized.to_string(),
                    now,
                    analyzed_delta.max(0)
                ],
            )?;
            conn.execute(
                "INSERT INTO user_profile_changelogs
                 (id, profile_id, version, change_type, change_summary, profile_data_snapshot, created_at)
                 VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6)",
                params![
                    format!("chg_{now}_created"),
                    id,
                    change_type,
                    change_summary,
                    sanitized.to_string(),
                    now
                ],
            )?;
            StoredProfile {
                id,
                user_id: user_id.to_string(),
                display_name: display_name.to_string(),
                user_name: user_name.to_string(),
                user_email: user_email.to_string(),
                data: sanitized,
                version: 1,
                created_at: now,
                last_analyzed_at: now,
                total_prompts_analyzed: analyzed_delta.max(0),
            }
        };
        Ok(profile)
    }

    pub fn profile_history(
        &self,
        user_id: &str,
        limit: usize,
    ) -> Result<Vec<ProfileChangelog>> {
        let conn = schema::open_connection(&self.profile_path())?;
        let profile_id: Option<String> = conn
            .query_row(
                "SELECT id FROM user_profiles WHERE user_id=?1 LIMIT 1",
                params![user_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(profile_id) = profile_id else {
            return Ok(Vec::new());
        };
        let mut statement = conn.prepare(
            "SELECT id, version, change_type, change_summary, created_at
             FROM user_profile_changelogs WHERE profile_id=?1 ORDER BY version DESC LIMIT ?2",
        )?;
        let rows = statement.query_map(
            params![profile_id, limit as i64],
            |row| {
                Ok(ProfileChangelog {
                    id: row.get(0)?,
                    version: row.get(1)?,
                    change_type: row.get(2)?,
                    change_summary: row.get(3)?,
                    created_at: row.get(4)?,
                })
            },
        )?;
        Ok(rows
            .filter_map(|row| row.ok())
            .collect())
    }

    pub fn profile_context(
        &self,
        user_id: &str,
    ) -> Result<Option<String>> {
        let Some(profile) = self.profile_get(user_id)? else {
            return Ok(None);
        };
        let data: ProfileData = serde_json::from_value(profile.data)
            .map_err(|error| {
                anyhow::anyhow!("profile data is invalid: {error}")
            })?;
        let mut lines = vec!["## User Profile".to_string()];
        if !data.preferences.is_empty() {
            lines.push("\n### Preferences".into());
            for item in data.preferences.iter().take(
                self.config
                    .user_profile_inject_preferences,
            ) {
                lines.push(format!(
                    "- {}: {} (confidence {:.2})",
                    blank_or(&item.category, "general"),
                    item.description,
                    item.confidence
                ));
            }
        }
        if !data.patterns.is_empty() {
            lines.push("\n### Patterns".into());
            for item in data
                .patterns
                .iter()
                .take(self.config.user_profile_inject_patterns)
            {
                lines.push(format!(
                    "- {}: {} (confidence {:.2})",
                    blank_or(&item.category, "general"),
                    item.description,
                    item.confidence
                ));
            }
        }
        if !data.workflows.is_empty() {
            lines.push("\n### Workflows".into());
            for item in data.workflows.iter().take(
                self.config
                    .user_profile_inject_workflows,
            ) {
                let steps = if item.steps.is_empty() {
                    String::new()
                } else {
                    format!(" Steps: {}", item.steps.join(" -> "))
                };
                lines.push(format!(
                    "- {}{}",
                    item.description, steps
                ));
            }
        }
        if !data.learning_paths.is_empty() {
            lines.push("\n### Learning paths".into());
            for path in data.learning_paths.iter().take(5) {
                lines.push(format!(
                    "- {}: {}",
                    path.topic,
                    if path.description.is_empty() {
                        path.chain.join(" -> ")
                    } else {
                        path.description.clone()
                    }
                ));
            }
        }
        if lines.len() == 1 {
            return Ok(None);
        }
        Ok(Some(lines.join("\n")))
    }

    pub fn profile_validate(
        &self,
        data: &Value,
    ) -> Result<ProfileData> {
        let parsed: ProfileData =
            serde_json::from_value(data.clone())?;
        if parsed.preferences.len() > 200
            || parsed.patterns.len() > 200
            || parsed.workflows.len() > 100
        {
            return crate::error::bail_validation(
                "profile contains too many items",
            );
        }
        Ok(parsed)
    }
}

fn blank_or<'a>(
    value: &'a str,
    fallback: &'a str,
) -> &'a str {
    if value.trim().is_empty() {
        fallback
    } else {
        value
    }
}
