//! Reader for OpenAI Codex CLI session history (`~/.codex/sessions`).

use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

use crate::codex_parse::parse_codex_file;
use crate::error::{HistoryError, Result};
use crate::formatting::{parse_rfc3339_ms, single_line};
use crate::harness::Harness;
use crate::reader::{line_timestamp, ConversationMeta};
use crate::session::SessionKind;
use crate::transcript::Transcript;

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
                kind: SessionKind::File,
            });
        }
        Ok(list)
    }

    /// Parse a single Codex rollout file into its Transcript.
    pub fn parse_file(path: &Path) -> Result<(ConversationMeta, Transcript)> {
        let (header, transcript) = parse_codex_file(path)?;
        let id = header.id.unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string()
        });
        let summary = transcript
            .first_user_text()
            .map(|text| single_line(text, 240));
        let meta = ConversationMeta {
            id,
            harness: Harness::Codex,
            path: header.cwd,
            created_at: header.created_at,
            file: path.to_path_buf(),
            summary,
            custom_title: None,
            updated_at: None,
            kind: SessionKind::File,
        };
        Ok((meta, transcript))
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

    pub fn get_transcript_by_id(&self, id: &str) -> Result<(ConversationMeta, Transcript)> {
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

        let (meta, transcript) = CodexReader::parse_file(file.path()).expect("parse");
        assert_eq!(meta.id, "abc-123");
        assert_eq!(meta.harness, Harness::Codex);
        assert_eq!(meta.path.as_deref(), Some("/tmp/proj"));
        assert_eq!(meta.summary.as_deref(), Some("hello world"));
        assert_eq!(transcript.turns.len(), 2, "user turn and assistant turn");
        let call = transcript.tool_calls().next().expect("shell call");
        assert_eq!(call.output.as_deref(), Some("file.txt"));
    }
}
