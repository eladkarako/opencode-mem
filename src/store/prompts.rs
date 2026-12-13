use super::*;
use crate::privacy::{is_fully_private, sanitize_memory_content};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptRow {
    pub id: String,
    pub session_id: String,
    pub message_id: String,
    pub project_path: Option<String>,
    pub content: String,
    pub created_at: i64,
    pub captured: bool,
    pub user_learning_captured: bool,
    pub linked_memory_id: Option<String>,
    pub capture_attempts: i64,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
}

impl Store {
    pub fn add_prompt(
        &self,
        session_id: &str,
        message_id: &str,
        project_path: Option<&str>,
        content: &str,
        provider_id: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<Option<String>> {
        let sanitized = sanitize_memory_content(content.trim());
        if sanitized.trim().is_empty()
            || is_fully_private(&sanitized)
        {
            return Ok(None);
        }
        let id = format!(
            "prompt_{}_{}",
            now_ms(),
            uuid::Uuid::new_v4().simple()
        );
        let conn = schema::open_connection(&self.prompts_path())?;
        conn.execute(
            "INSERT INTO user_prompts
             (id, session_id, message_id, project_path, content, created_at, captured,
              user_learning_captured, capture_attempts, provider_id, model_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 0, 0, ?7, ?8)",
            params![
                id,
                session_id,
                message_id,
                project_path,
                sanitized,
                now_ms(),
                provider_id,
                model_id
            ],
        )?;
        Ok(Some(id))
    }

    pub fn list_prompts(
        &self,
        session_id: Option<&str>,
        uncaptured_only: bool,
        limit: usize,
    ) -> Result<Vec<PromptRow>> {
        let conn = schema::open_connection(&self.prompts_path())?;
        let mut sql = String::from(
            "SELECT id, session_id, message_id, project_path, content, created_at, captured,
                    user_learning_captured, linked_memory_id, capture_attempts, provider_id, model_id
             FROM user_prompts WHERE 1=1",
        );
        if session_id.is_some() {
            sql.push_str(" AND session_id=?1");
        }
        if uncaptured_only {
            sql.push_str(" AND captured=0");
        }
        sql.push_str(" ORDER BY created_at DESC LIMIT ?2");
        let limit = limit.max(1) as i64;
        let mut statement = conn.prepare(&sql)?;
        let rows = if let Some(session) = session_id {
            statement.query_map(
                params![session, limit],
                prompt_from_row,
            )?
        } else {
            statement.query_map(
                params![Option::<String>::None, limit],
                prompt_from_row,
            )?
        };
        Ok(rows
            .filter_map(|row| row.ok())
            .collect())
    }

    pub fn uncaptured_prompts_for_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<PromptRow>> {
        let conn = schema::open_connection(&self.prompts_path())?;
        let mut statement = conn.prepare(
            "SELECT id, session_id, message_id, project_path, content, created_at, captured,
                    user_learning_captured, linked_memory_id, capture_attempts, provider_id, model_id
             FROM user_prompts WHERE session_id=?1 AND captured=0 ORDER BY created_at ASC",
        )?;
        let rows = statement
            .query_map(params![session_id], prompt_from_row)?;
        Ok(rows
            .filter_map(|row| row.ok())
            .collect())
    }

    pub fn mark_prompt_captured(
        &self,
        prompt_id: &str,
        memory_id: &str,
    ) -> Result<()> {
        let conn = schema::open_connection(&self.prompts_path())?;
        conn.execute(
            "UPDATE user_prompts SET captured=1, linked_memory_id=?1 WHERE id=?2",
            params![memory_id, prompt_id],
        )?;
        Ok(())
    }

    pub fn mark_prompt_learning(
        &self,
        prompt_id: &str,
    ) -> Result<()> {
        let conn = schema::open_connection(&self.prompts_path())?;
        conn.execute(
            "UPDATE user_prompts SET user_learning_captured=1 WHERE id=?1",
            params![prompt_id],
        )?;
        Ok(())
    }

    pub fn bump_prompt_attempts(
        &self,
        prompt_id: &str,
    ) -> Result<()> {
        let conn = schema::open_connection(&self.prompts_path())?;
        conn.execute(
            "UPDATE user_prompts SET capture_attempts=capture_attempts+1 WHERE id=?1",
            params![prompt_id],
        )?;
        Ok(())
    }

    pub fn count_prompts_since(
        &self,
        cutoff_ms: i64,
    ) -> Result<i64> {
        let conn = schema::open_connection(&self.prompts_path())?;
        let count = conn
            .query_row(
                "SELECT COUNT(*) FROM user_prompts WHERE created_at >= ?1",
                params![cutoff_ms],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0);
        Ok(count)
    }

    pub fn recent_prompt_texts(
        &self,
        limit: usize,
    ) -> Result<Vec<String>> {
        let conn = schema::open_connection(&self.prompts_path())?;
        let mut statement =
            conn.prepare("SELECT content FROM user_prompts ORDER BY created_at DESC LIMIT ?1")?;
        let rows = statement
            .query_map(params![limit.max(1) as i64], |row| {
                row.get::<_, String>(0)
            })?;
        Ok(rows
            .filter_map(|row| row.ok())
            .collect())
    }

    pub fn delete_old_prompts(
        &self,
        cutoff_ms: i64,
    ) -> Result<usize> {
        let conn = schema::open_connection(&self.prompts_path())?;
        let deleted = conn.execute(
            "DELETE FROM user_prompts WHERE created_at < ?1",
            params![cutoff_ms],
        )?;
        Ok(deleted)
    }

    pub fn uncaptured_count(&self) -> Result<i64> {
        let conn = schema::open_connection(&self.prompts_path())?;
        Ok(conn
            .query_row(
                "SELECT COUNT(*) FROM user_prompts WHERE captured=0",
                [],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }
}

fn prompt_from_row(
    row: &rusqlite::Row<'_>
) -> rusqlite::Result<PromptRow> {
    Ok(PromptRow {
        id: row.get(0)?,
        session_id: row.get(1)?,
        message_id: row.get(2)?,
        project_path: row.get(3)?,
        content: row.get(4)?,
        created_at: row.get(5)?,
        captured: row
            .get::<_, Option<i64>>(6)?
            .unwrap_or(0)
            == 1,
        user_learning_captured: row
            .get::<_, Option<i64>>(7)?
            .unwrap_or(0)
            == 1,
        linked_memory_id: row.get(8)?,
        capture_attempts: row
            .get::<_, Option<i64>>(9)?
            .unwrap_or(0),
        provider_id: row.get(10)?,
        model_id: row.get(11)?,
    })
}
