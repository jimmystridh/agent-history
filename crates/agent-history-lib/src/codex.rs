//! Reader for OpenAI Codex CLI session history (`~/.codex/sessions`).

use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

use crate::error::{HistoryError, Result};
use crate::harness::Harness;
use crate::reader::{line_timestamp, ConversationMeta, Message};

/// Reader for Codex CLI session rollouts stored under `~/.codex/sessions`.
pub struct CodexReader {
    sessions_root: PathBuf,
}

impl CodexReader {
    /// Create a reader rooted at `~/.codex/sessions`.
    pub fn new() -> Self {
        let root = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from(""))
            .join(".codex")
            .join("sessions");
        Self {
            sessions_root: root,
        }
    }

    /// Create a reader rooted at an explicit directory (used for tests/overrides).
    pub fn with_root(dir: PathBuf) -> Self {
        Self { sessions_root: dir }
    }

    pub fn sessions_root(&self) -> &Path {
        &self.sessions_root
    }

    /// True if the Codex sessions directory exists.
    pub fn exists(&self) -> bool {
        self.sessions_root.exists()
    }

    pub fn list_sessions(&self) -> Result<Vec<ConversationMeta>> {
        if !self.sessions_root.exists() {
            return Ok(vec![]);
        }
        let mut list = Vec::new();
        for entry in WalkDir::new(&self.sessions_root)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let path = entry.path();
            if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }

            let mut id = String::new();
            let mut cwd: Option<String> = None;
            let mut created_at: Option<i64> = None;
            let mut first_user: Option<String> = None;
            let mut git_branch: Option<String> = None;
            let mut has_data = false;
            let mut line_count = 0usize;

            if let Ok(file) = File::open(path) {
                for line_str in BufReader::new(file)
                    .lines()
                    .map_while(std::result::Result::ok)
                {
                    line_count += 1;
                    // Listing only needs the head of the file (session_meta + first user msg).
                    if line_count > 50 {
                        break;
                    }
                    let v: Value = match serde_json::from_str(&line_str) {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    has_data = true;
                    let t = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
                    let payload = v.get("payload");

                    if t == "session_meta" {
                        if let Some(p) = payload {
                            if id.is_empty() {
                                id = p
                                    .get("id")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string();
                            }
                            if cwd.is_none() {
                                cwd = p.get("cwd").and_then(|x| x.as_str()).map(|s| s.to_string());
                            }
                            if created_at.is_none() {
                                created_at = p
                                    .get("timestamp")
                                    .and_then(|x| x.as_str())
                                    .and_then(parse_rfc3339_ms);
                            }
                            if git_branch.is_none() {
                                git_branch = p
                                    .get("git")
                                    .and_then(|g| g.get("branch"))
                                    .and_then(|x| x.as_str())
                                    .map(|s| s.to_string());
                            }
                        }
                    }

                    if created_at.is_none() {
                        created_at = line_timestamp(&v);
                    }

                    if first_user.is_none() && t == "event_msg" {
                        if let Some(pt) =
                            payload.and_then(|p| p.get("type")).and_then(|x| x.as_str())
                        {
                            if pt == "user_message" {
                                first_user = payload
                                    .and_then(|p| p.get("message"))
                                    .and_then(|x| x.as_str())
                                    .map(|s| s.to_string());
                            }
                        }
                    }
                }
            }

            if !has_data {
                continue;
            }
            if id.is_empty() {
                id = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
            }

            let summary = first_user
                .as_deref()
                .map(|s| single_line(s, 240))
                .or_else(|| git_branch.clone());

            list.push(ConversationMeta {
                id,
                harness: Harness::Codex,
                path: cwd,
                created_at,
                file: path.to_path_buf(),
                summary,
                custom_title: git_branch,
                updated_at: None,
                is_mission: false,
            });
        }
        Ok(list)
    }

    /// Parse a single Codex rollout file into messages.
    pub fn parse_file(path: &Path) -> Result<(ConversationMeta, Vec<Message>)> {
        let f = File::open(path)?;
        let mut msgs = Vec::new();
        let mut id = String::new();
        let mut cwd: Option<String> = None;
        let mut created_at: Option<i64> = None;
        let mut current_model: Option<String> = None;

        for line in BufReader::new(f).lines() {
            let line = line?;
            let v: Value = match serde_json::from_str(&line) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let t = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
            let payload = v.get("payload");

            if t == "session_meta" {
                if let Some(p) = payload {
                    if id.is_empty() {
                        id = p
                            .get("id")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string();
                    }
                    if cwd.is_none() {
                        cwd = p.get("cwd").and_then(|x| x.as_str()).map(|s| s.to_string());
                    }
                    if created_at.is_none() {
                        created_at = p
                            .get("timestamp")
                            .and_then(|x| x.as_str())
                            .and_then(parse_rfc3339_ms);
                    }
                }
            }
            if t == "turn_context" {
                if let Some(m) = payload
                    .and_then(|p| p.get("model"))
                    .and_then(|x| x.as_str())
                {
                    if !m.is_empty() {
                        current_model = Some(m.to_string());
                    }
                }
            }
            if created_at.is_none() {
                created_at = line_timestamp(&v);
            }

            if t != "response_item" && t != "event_msg" {
                continue;
            }
            let pt = payload
                .and_then(|p| p.get("type"))
                .and_then(|x| x.as_str())
                .unwrap_or("");

            match (t, pt) {
                ("response_item", "message") => {
                    if let Some(p) = payload {
                        let role = p
                            .get("role")
                            .and_then(|x| x.as_str())
                            .unwrap_or("assistant");
                        if let Some(arr) = p.get("content").and_then(|x| x.as_array()) {
                            let parts: Vec<String> = arr
                                .iter()
                                .filter_map(|c| {
                                    c.get("text")
                                        .and_then(|x| x.as_str())
                                        .map(|s| s.to_string())
                                })
                                .collect();
                            let text = parts.join("\n");
                            if !text.trim().is_empty() {
                                let model = if role == "assistant" {
                                    current_model.clone()
                                } else {
                                    None
                                };
                                msgs.push(Message {
                                    role: role.into(),
                                    content: text,
                                    model,
                                });
                            }
                        }
                    }
                }
                ("response_item", "reasoning") => {
                    if let Some(p) = payload {
                        let summary = p
                            .get("summary")
                            .and_then(|x| x.as_array())
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|s| {
                                        s.get("text").and_then(|x| x.as_str()).map(String::from)
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                            .unwrap_or_default();
                        if !summary.trim().is_empty() {
                            msgs.push(Message {
                                role: "assistant".into(),
                                content: format!("💭 {}", summary),
                                model: current_model.clone(),
                            });
                        }
                    }
                }
                ("response_item", "function_call") => {
                    if let Some(p) = payload {
                        let name = p.get("name").and_then(|x| x.as_str()).unwrap_or("tool");
                        let args = p.get("arguments").and_then(|x| x.as_str()).unwrap_or("");
                        let mut pretty = format!("▶ Tool: {}\n", name);
                        if let Ok(parsed) = serde_json::from_str::<Value>(args) {
                            if let Some(cmd) = parsed.get("command").and_then(|x| x.as_array()) {
                                let cmd_str: Vec<String> = cmd
                                    .iter()
                                    .filter_map(|c| c.as_str().map(String::from))
                                    .collect();
                                if !cmd_str.is_empty() {
                                    pretty.push_str(&format!(
                                        "Command:\n```bash\n{}\n```\n",
                                        cmd_str.join(" ")
                                    ));
                                }
                            }
                            if let Some(workdir) = parsed.get("workdir").and_then(|x| x.as_str()) {
                                pretty.push_str(&format!("Workdir: {}\n", workdir));
                            }
                        }
                        msgs.push(Message {
                            role: "assistant".into(),
                            content: pretty,
                            model: current_model.clone(),
                        });
                    }
                }
                ("response_item", "function_call_output") => {
                    if let Some(p) = payload {
                        let output = p.get("output").and_then(|x| x.as_str()).unwrap_or("");
                        let text = if let Ok(parsed) = serde_json::from_str::<Value>(output) {
                            parsed
                                .get("output")
                                .and_then(|x| x.as_str())
                                .map(String::from)
                                .unwrap_or_else(|| output.to_string())
                        } else {
                            output.to_string()
                        };
                        if !text.trim().is_empty() {
                            msgs.push(Message {
                                role: "tool".into(),
                                content: format!("◀ Tool Result\n\n````\n{}\n````\n", text),
                                model: None,
                            });
                        }
                    }
                }
                ("event_msg", "user_message") => {
                    // Already captured via response_item message; skip to avoid duplicates.
                }
                ("event_msg", "agent_message") => {
                    if let Some(p) = payload {
                        if let Some(text) = p.get("message").and_then(|x| x.as_str()) {
                            if !text.trim().is_empty() {
                                msgs.push(Message {
                                    role: "assistant".into(),
                                    content: text.to_string(),
                                    model: None,
                                });
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        if id.is_empty() {
            id = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
        }
        let summary = msgs
            .iter()
            .find(|m| m.role == "user" && !m.content.trim().is_empty())
            .map(|m| single_line(&m.content, 240));
        let meta = ConversationMeta {
            id,
            harness: Harness::Codex,
            path: cwd,
            created_at,
            file: path.to_path_buf(),
            summary,
            custom_title: None,
            updated_at: None,
            is_mission: false,
        };
        Ok((meta, msgs))
    }

    /// Find a session file by id, scanning the sessions tree.
    pub fn find_file_by_id(&self, id: &str) -> Option<PathBuf> {
        if !self.sessions_root.exists() {
            return None;
        }
        for entry in WalkDir::new(&self.sessions_root)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    if stem.contains(id) {
                        return Some(path.to_path_buf());
                    }
                }
            }
        }
        None
    }

    pub fn get_messages_by_id(&self, id: &str) -> Result<(ConversationMeta, Vec<Message>)> {
        let file = self
            .find_file_by_id(id)
            .ok_or_else(|| HistoryError::SessionNotFound(PathBuf::from(id)))?;
        Self::parse_file(&file)
    }
}

impl Default for CodexReader {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_rfc3339_ms(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|dt| dt.timestamp_millis())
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
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn write_jsonl(lines: &[&str]) -> NamedTempFile {
        let mut file = tempfile::Builder::new()
            .prefix("codex-test-")
            .suffix(".jsonl")
            .tempfile()
            .unwrap();
        for line in lines {
            writeln!(file, "{}", line).unwrap();
        }
        file.flush().unwrap();
        file
    }

    #[test]
    fn parses_codex_session_messages() {
        let file = write_jsonl(&[
            r#"{"timestamp":"2025-11-03T16:01:03.760Z","type":"session_meta","payload":{"id":"abc-123","cwd":"/tmp/proj","git":{"branch":"main"}}}"#,
            r#"{"timestamp":"2025-11-03T16:02:01.771Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"hello world"}]}}"#,
            r#"{"timestamp":"2025-11-03T16:02:05.909Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"hi there"}]}}"#,
            r#"{"timestamp":"2025-11-03T16:03:00.000Z","type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":[\"zsh\",\"-lc\",\"ls\"]}","call_id":"c1"}}"#,
            r#"{"timestamp":"2025-11-03T16:03:01.000Z","type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"{\"output\":\"file.txt\"}"}}"#,
        ]);

        let (meta, msgs) = CodexReader::parse_file(file.path()).expect("parse");
        assert_eq!(meta.id, "abc-123");
        assert_eq!(meta.harness, Harness::Codex);
        assert_eq!(meta.path.as_deref(), Some("/tmp/proj"));
        let user: Vec<_> = msgs.iter().filter(|m| m.role == "user").collect();
        assert_eq!(user.len(), 1);
        assert!(user[0].content.contains("hello world"));
        let assistant: Vec<_> = msgs.iter().filter(|m| m.role == "assistant").collect();
        assert_eq!(assistant.len(), 2); // message + function_call
        let tools: Vec<_> = msgs.iter().filter(|m| m.role == "tool").collect();
        assert_eq!(tools.len(), 1);
        assert!(tools[0].content.contains("file.txt"));
    }
}
