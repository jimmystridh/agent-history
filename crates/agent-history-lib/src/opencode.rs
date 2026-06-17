//! Reader for OpenCode session history (`~/.local/share/opencode/opencode.db`).

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::{HistoryError, Result};
use crate::harness::Harness;
use crate::reader::{ConversationMeta, Message};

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
            let summary = if title.trim().is_empty() {
                None
            } else {
                Some(single_line(&title, 240))
            };
            let custom_title = agent
                .as_deref()
                .map(|a| format!("[{}]", a))
                .or_else(|| (!title.trim().is_empty()).then(|| title.clone()));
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
                is_mission: false,
            });
            // time_archived retained for future use.
            let _ = time_archived;
        }
        Ok(list)
    }

    pub fn get_messages_by_id(&self, id: &str) -> Result<(ConversationMeta, Vec<Message>)> {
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
        let mut msgs = Vec::new();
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
            let role = mdata
                .get("role")
                .and_then(|x| x.as_str())
                .unwrap_or("assistant");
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
            let parts = load_parts_for_message(&conn, mid);
            let content = render_parts(&parts, role);
            if !content.trim().is_empty() {
                msgs.push(Message {
                    role: normalize_role(role),
                    content,
                    model,
                });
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
            is_mission: false,
        };
        Ok((meta, msgs))
    }
}

impl Default for OpenCodeReader {
    fn default() -> Self {
        Self::new()
    }
}

fn load_parts_for_message(conn: &Connection, message_id: &str) -> Vec<Value> {
    let mut stmt = match conn
        .prepare("SELECT data FROM part WHERE message_id = ?1 ORDER BY time_created, id")
    {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    stmt.query_map(rusqlite::params![message_id], |row| {
        let data: String = row.get(0)?;
        let val: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
        Ok(val)
    })
    .ok()
    .into_iter()
    .flatten()
    .filter_map(std::result::Result::ok)
    .collect()
}

fn render_parts(parts: &[Value], role: &str) -> String {
    let mut out = String::new();
    for p in parts {
        let ptype = p.get("type").and_then(|x| x.as_str()).unwrap_or("");
        match ptype {
            "text" => {
                if let Some(text) = p.get("text").and_then(|x| x.as_str()) {
                    if !text.trim().is_empty() {
                        out.push_str(text);
                        out.push('\n');
                    }
                }
            }
            "reasoning" => {
                if let Some(text) = p.get("text").and_then(|x| x.as_str()) {
                    if !text.trim().is_empty() {
                        out.push_str(&format!("💭 {}\n", text));
                    }
                }
            }
            "tool" => {
                let name = p.get("tool").and_then(|x| x.as_str()).unwrap_or("tool");
                let state = p.get("state");
                let status = state
                    .and_then(|s| s.get("status"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("");
                let input = state.and_then(|s| s.get("input"));
                if role == "assistant" || status == "completed" || status == "running" {
                    out.push_str(&format!("▶ Tool: {}\n", name));
                    if let Some(inp) = input {
                        if let Some(pattern) = inp.get("pattern").and_then(|x| x.as_str()) {
                            out.push_str(&format!("Pattern: {}\n", pattern));
                        }
                        if let Some(command) = inp.get("command").and_then(|x| x.as_str()) {
                            out.push_str(&format!("```bash\n{}\n```\n", command));
                        }
                        if let Some(file_path) = inp.get("filePath").and_then(|x| x.as_str()) {
                            out.push_str(&format!("File: {}\n", file_path));
                        }
                    }
                    if let Some(output) =
                        state.and_then(|s| s.get("output")).and_then(|x| x.as_str())
                    {
                        if !output.trim().is_empty() {
                            out.push_str(&format!("````\n{}\n````\n", output));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out.trim_end().to_string()
}

fn normalize_role(role: &str) -> String {
    let r = role.to_lowercase();
    if r.contains("user") {
        "user".into()
    } else if r.contains("assistant") || r.contains("agent") {
        "assistant".into()
    } else {
        r
    }
}

fn single_line(s: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = false;
    for ch in s.chars() {
        if ch == '\n' || ch == '\r' {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
            continue;
        }
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(ch);
            last_space = false;
        }
        if out.chars().count() >= max_chars {
            break;
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_text_and_tool_parts() {
        let parts: Vec<Value> = vec![
            serde_json::json!({"type":"text","text":"hello world"}),
            serde_json::json!({"type":"tool","tool":"grep","state":{"status":"completed","input":{"pattern":"foo","path":"/tmp"},"output":"found 1"}}),
        ];
        let rendered = render_parts(&parts, "assistant");
        assert!(rendered.contains("hello world"));
        assert!(rendered.contains("▶ Tool: grep"));
        assert!(rendered.contains("found 1"));
    }
}
