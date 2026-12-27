//! Reader for OpenCode session history (`~/.local/share/opencode/opencode.db`).

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::{HistoryError, Result};
use crate::formatting::{normalize_role, single_line};
use crate::harness::Harness;
use crate::reader::ConversationMeta;
use crate::session::SessionKind;
use crate::transcript::{
    ChildRef, Part, Role, TokenUsage, ToolCall, Transcript, TranscriptBuilder, TurnMeta,
};

/// Reader for OpenCode sessions stored in the local SQLite database.
pub struct OpenCodeReader {
    db_path: PathBuf,
}

impl OpenCodeReader {
    /// Create a reader for the default OpenCode database location.
    pub fn new() -> Self {
        let db_path = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from(""))
            .join(".local")
            .join("share")
            .join("opencode")
            .join("opencode.db");
        Self { db_path }
    }

    /// Create a reader for an explicit database path.
    pub fn with_db(db_path: PathBuf) -> Self {
        Self { db_path }
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn exists(&self) -> bool {
        self.db_path.exists()
    }

    /// When OpenCode last changed a session, for cheap change detection.
    pub fn session_updated_at(&self, id: &str) -> Option<i64> {
        self.connect()
            .ok()?
            .query_row(
                "SELECT max(s.time_updated, coalesce((SELECT max(time_updated) FROM part WHERE session_id = s.id), 0))
                 FROM session s WHERE s.id = ?1",
                [id],
                |row| row.get(0),
            )
            .ok()
    }

    fn connect(&self) -> Result<Connection> {
        let conn = Connection::open_with_flags(
            &self.db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_secs(2))?;
        Ok(conn)
    }

    pub fn list_sessions(&self) -> Result<Vec<ConversationMeta>> {
        if !self.db_path.exists() {
            return Ok(vec![]);
        }
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT id, title, directory, time_created, time_updated, time_archived, agent
             FROM session
             WHERE parent_id IS NULL
             ORDER BY time_created DESC",
        )?;
        let mut list = Vec::new();
        let rows = stmt.query_map([], |row| {
            let id: String = row.get(0)?;
            let title: String = row.get(1)?;
            let directory: String = row.get(2)?;
            let time_created: i64 = row.get(3)?;
            let time_updated: i64 = row.get(4)?;
            let time_archived: Option<i64> = row.get(5)?;
            let agent: Option<String> = row.get(6)?;
            Ok((
                id,
                title,
                directory,
                time_created,
                time_updated,
                time_archived,
                agent,
            ))
        })?;
        for row in rows {
            let (id, title, directory, time_created, time_updated, time_archived, agent) = row?;
            let title = Some(title).filter(|title| !title.trim().is_empty());
            let summary = title.as_deref().map(|title| single_line(title, 240));
            let custom_title = title.or_else(|| agent.map(|agent| format!("[{agent}]")));
            list.push(ConversationMeta {
                id,
                harness: Harness::Opencode,
                path: if directory.is_empty() {
                    None
                } else {
                    Some(directory)
                },
                created_at: Some(time_created),
                file: self.db_path.clone(),
                summary,
                custom_title,
                updated_at: Some(time_updated),
                kind: SessionKind::OpenCode,
                archived: false,
                git_branch: None,
                model: None,
            });
            // time_archived retained for future use.
            let _ = time_archived;
        }
        Ok(list)
    }

    pub fn get_transcript_by_id(&self, id: &str) -> Result<(ConversationMeta, Transcript)> {
        if !self.db_path.exists() {
            return Err(HistoryError::SessionNotFound(PathBuf::from(id)));
        }
        let conn = self.connect()?;

        // Session metadata
        let meta_row = conn.query_row(
            "SELECT id, title, directory, time_created FROM session WHERE id = ?1",
            rusqlite::params![id],
            |row| {
                let id: String = row.get(0)?;
                let title: String = row.get(1)?;
                let directory: String = row.get(2)?;
                let time_created: i64 = row.get(3)?;
                Ok((id, title, directory, time_created))
            },
        );
        let (sid, title, directory, time_created) =
            meta_row.map_err(|_| HistoryError::SessionNotFound(PathBuf::from(id)))?;
        let summary = if title.trim().is_empty() {
            None
        } else {
            Some(single_line(&title, 240))
        };

        // Messages with their parts.
        let mut builder = TranscriptBuilder::new();
        let mut stmt = conn.prepare(
            "SELECT id, data FROM message WHERE session_id = ?1 ORDER BY time_created, id",
        )?;
        let message_ids: Vec<(String, Value)> = stmt
            .query_map(rusqlite::params![id], |row| {
                let mid: String = row.get(0)?;
                let data: String = row.get(1)?;
                let val: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
                Ok((mid, val))
            })?
            .filter_map(std::result::Result::ok)
            .collect();

        for (mid, mdata) in &message_ids {
            let role = match normalize_role(
                mdata
                    .get("role")
                    .and_then(|x| x.as_str())
                    .unwrap_or("assistant"),
            )
            .as_str()
            {
                "user" => Role::User,
                _ => Role::Assistant,
            };
            let model = mdata
                .get("modelID")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string())
                .or_else(|| {
                    mdata
                        .get("model")
                        .and_then(|m| m.get("modelID"))
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string())
                });
            let meta = TurnMeta {
                model: model.clone(),
                timestamp_ms: mdata
                    .get("time")
                    .and_then(|t| t.get("created"))
                    .and_then(Value::as_i64),
            };
            let usage = mdata.get("tokens").map(message_usage);
            for (part_id, part) in load_parts_for_message(&conn, mid) {
                if let Some(part) = transcript_part(&part_id, &part) {
                    let part_role = match part {
                        Part::Text { .. } => role,
                        _ => Role::Assistant,
                    };
                    builder.push(mid, part_role, meta.clone(), part);
                }
            }
            if let Some(usage) = usage {
                let context_tokens = usage.input + usage.cached + usage.cache_write;
                builder.add_response_usage(model, usage, Some(context_tokens));
            }
        }

        let meta = ConversationMeta {
            id: sid,
            harness: Harness::Opencode,
            path: if directory.is_empty() {
                None
            } else {
                Some(directory)
            },
            created_at: Some(time_created),
            file: self.db_path.clone(),
            summary,
            custom_title: None,
            updated_at: None,
            kind: SessionKind::OpenCode,
            archived: false,
            git_branch: None,
            model: None,
        };
        Ok((meta, builder.finish()))
    }
}

impl Default for OpenCodeReader {
    fn default() -> Self {
        Self::new()
    }
}

fn load_parts_for_message(conn: &Connection, message_id: &str) -> Vec<(String, Value)> {
    let mut stmt = match conn
        .prepare("SELECT id, data FROM part WHERE message_id = ?1 ORDER BY time_created, id")
    {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    stmt.query_map(rusqlite::params![message_id], |row| {
        let id: String = row.get(0)?;
        let data: String = row.get(1)?;
        let val: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
        Ok((id, val))
    })
    .ok()
    .into_iter()
    .flatten()
    .filter_map(std::result::Result::ok)
    .collect()
}

fn message_usage(tokens: &Value) -> TokenUsage {
    let field = |v: Option<&Value>| v.and_then(Value::as_u64).unwrap_or(0);
    let cache = tokens.get("cache");
    TokenUsage {
        input: field(tokens.get("input")),
        output: field(tokens.get("output")) + field(tokens.get("reasoning")),
        cached: field(cache.and_then(|c| c.get("read"))),
        cache_write: field(cache.and_then(|c| c.get("write"))),
    }
}

fn transcript_part(part_id: &str, part: &Value) -> Option<Part> {
    let text = |key: &str| part.get(key).and_then(Value::as_str).unwrap_or("");
    match text("type") {
        "text" if !text("text").trim().is_empty() => Some(Part::Text {
            key: part_id.into(),
            text: text("text").into(),
        }),
        "reasoning" if !text("text").trim().is_empty() => Some(Part::Thinking {
            key: part_id.into(),
            text: text("text").into(),
        }),
        "compaction" => Some(Part::Notice {
            key: part_id.into(),
            text: "Context compacted".into(),
        }),
        "tool" => {
            let state = part.get("state").unwrap_or(&Value::Null);
            let input = state.get("input").cloned().unwrap_or(Value::Null);
            let mut call = ToolCall::new(part_id, text("tool"), input);
            match state.get("status").and_then(Value::as_str) {
                Some("completed") => call.finish(
                    state
                        .get("output")
                        .and_then(Value::as_str)
                        .map(String::from),
                    false,
                ),
                Some("error") => call.finish(
                    state.get("error").and_then(Value::as_str).map(String::from),
                    true,
                ),
                _ => {}
            }
            let time = state.get("time");
            call.duration_ms =
                time.and_then(|t| Some(t.get("end")?.as_i64()? - t.get("start")?.as_i64()?));
            if let Some(child) = state
                .get("metadata")
                .and_then(|m| m.get("sessionId"))
                .and_then(Value::as_str)
            {
                call.child = Some(ChildRef {
                    id: child.to_string(),
                    file: None,
                });
            }
            Some(Part::ToolCall(call))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::ToolKind;

    #[test]
    fn sessions_go_by_their_title_not_their_agent() {
        let home = tempfile::tempdir().unwrap();
        let roots = crate::fixtures::build_fixture_home(home.path(), 1_765_000_000_000).unwrap();
        let history = crate::AgentHistory::with_roots(roots);
        let titles: Vec<String> = history
            .list_sessions(Some(Harness::Opencode))
            .iter()
            .filter_map(|meta| meta.title().map(String::from))
            .collect();
        assert!(!titles.is_empty());
        assert!(
            titles.iter().all(|title| !title.starts_with('[')),
            "{titles:?}"
        );
    }

    #[test]
    fn maps_text_and_tool_parts() {
        let text = transcript_part(
            "p1",
            &serde_json::json!({"type":"text","text":"hello world"}),
        );
        assert!(matches!(text, Some(Part::Text { .. })));

        let tool = transcript_part(
            "p2",
            &serde_json::json!({"type":"tool","tool":"grep","state":{"status":"completed","input":{"pattern":"foo","path":"/tmp"},"output":"found 1","time":{"start":10,"end":25},"metadata":{"sessionId":"ses_child"}}}),
        );
        let Some(Part::ToolCall(call)) = tool else {
            panic!("expected a tool call");
        };
        assert_eq!(call.kind, ToolKind::Search);
        assert_eq!(call.target, "foo");
        assert_eq!(call.output.as_deref(), Some("found 1"));
        assert_eq!(call.duration_ms, Some(15));
        assert_eq!(call.child.map(|c| c.id).as_deref(), Some("ses_child"));
    }

    #[test]
    fn skips_step_markers() {
        assert!(transcript_part("p", &serde_json::json!({"type":"step-start"})).is_none());
    }
}
