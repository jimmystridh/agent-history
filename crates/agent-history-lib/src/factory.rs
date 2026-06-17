//! Reader for Factory Droid history (`~/.factory`): interactive sessions and missions.

use serde::Deserialize;
use serde_json::Value;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

use crate::error::{HistoryError, Result};
use crate::harness::Harness;
use crate::reader::{line_timestamp, ChatReader, ConversationMeta, Message};

/// Reader for Factory Droid sessions and missions stored under `~/.factory`.
pub struct FactoryReader {
    sessions_root: PathBuf,
    missions_root: PathBuf,
}

impl FactoryReader {
    /// Create a reader rooted at `~/.factory`.
    pub fn new() -> Self {
        let factory = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from(""))
            .join(".factory");
        Self {
            sessions_root: factory.join("sessions"),
            missions_root: factory.join("missions"),
        }
    }

    /// Create a reader rooted at an explicit factory directory.
    pub fn with_root(factory_dir: PathBuf) -> Self {
        Self {
            sessions_root: factory_dir.join("sessions"),
            missions_root: factory_dir.join("missions"),
        }
    }

    pub fn sessions_root(&self) -> &Path {
        &self.sessions_root
    }

    pub fn missions_root(&self) -> &Path {
        &self.missions_root
    }

    pub fn exists(&self) -> bool {
        self.sessions_root.exists() || self.missions_root.exists()
    }

    /// List all Droid entries: interactive sessions plus missions.
    pub fn list_all(&self) -> Result<Vec<ConversationMeta>> {
        let mut out = self.list_sessions()?;
        out.extend(self.list_missions()?);
        Ok(out)
    }

    pub fn list_sessions(&self) -> Result<Vec<ConversationMeta>> {
        if !self.sessions_root.exists() {
            return Ok(vec![]);
        }
        let mut list = Vec::new();
        for entry in WalkDir::new(&self.sessions_root)
            .max_depth(2)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let path = entry.path();
            if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let mut id = String::new();
            let mut cwd: Option<String> = None;
            let mut title: Option<String> = None;
            let mut created_at: Option<i64> = None;
            let mut first_user: Option<String> = None;
            let mut has_data = false;
            let mut line_count = 0usize;

            if let Ok(file) = fs::File::open(path) {
                for line_str in BufReader::new(file)
                    .lines()
                    .map_while(std::result::Result::ok)
                {
                    line_count += 1;
                    // Listing only needs metadata from the head of the file;
                    // full previews are loaded lazily by the first-message worker.
                    if line_count > 50 {
                        break;
                    }
                    let v: Value = match serde_json::from_str(&line_str) {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    has_data = true;
                    let t = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
                    if t == "session_start" {
                        if id.is_empty() {
                            id = v
                                .get("id")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string();
                        }
                        if cwd.is_none() {
                            cwd = v.get("cwd").and_then(|x| x.as_str()).map(|s| s.to_string());
                        }
                        if title.is_none() {
                            title = v
                                .get("title")
                                .and_then(|x| x.as_str())
                                .map(|s| s.to_string());
                        }
                    }
                    if created_at.is_none() {
                        created_at = line_timestamp(&v);
                    }
                    if first_user.is_none() && t == "message" {
                        if let Some(role) = v
                            .get("message")
                            .and_then(|m| m.get("role"))
                            .and_then(|x| x.as_str())
                        {
                            if role == "user" {
                                first_user = v
                                    .get("message")
                                    .and_then(|m| m.get("content"))
                                    .and_then(|c| c.as_array())
                                    .map(|arr| {
                                        arr.iter()
                                            .filter_map(|p| {
                                                p.get("text")
                                                    .and_then(|x| x.as_str())
                                                    .map(String::from)
                                            })
                                            .collect::<Vec<_>>()
                                            .join("\n")
                                    });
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
            let summary = title
                .as_deref()
                .map(|s| single_line(s, 240))
                .or_else(|| first_user.as_deref().map(|s| single_line(s, 240)));
            list.push(ConversationMeta {
                id,
                harness: Harness::Droid,
                path: cwd,
                created_at,
                file: path.to_path_buf(),
                summary,
                custom_title: title,
                updated_at: None,
                is_mission: false,
            });
        }
        Ok(list)
    }

    pub fn list_missions(&self) -> Result<Vec<ConversationMeta>> {
        if !self.missions_root.exists() {
            return Ok(vec![]);
        }
        let mut list = Vec::new();
        for entry in fs::read_dir(&self.missions_root)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let id = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            if id.is_empty() {
                continue;
            }

            let state = load_mission_state(&path);
            let progress_title = read_mission_progress_title(&path);
            let mission_md_summary = read_mission_md_summary(&path);

            let cwd = state
                .as_ref()
                .and_then(|s| s.working_directory.clone())
                .or_else(|| read_working_directory_txt(&path));
            let created_at = state
                .as_ref()
                .and_then(|s| s.created_at.as_deref())
                .and_then(parse_rfc3339_ms);
            let summary = progress_title
                .as_deref()
                .map(|s| single_line(s, 240))
                .or_else(|| mission_md_summary.as_deref().map(|s| single_line(s, 240)));
            let custom_title = progress_title.clone();

            list.push(ConversationMeta {
                id,
                harness: Harness::Droid,
                path: cwd,
                created_at,
                file: path.clone(),
                summary,
                custom_title,
                updated_at: state
                    .as_ref()
                    .and_then(|s| s.updated_at.as_deref())
                    .and_then(parse_rfc3339_ms),
                is_mission: true,
            });
        }
        Ok(list)
    }

    /// Parse a Droid session file. Reuses the Claude Code block parser since
    /// Droid sessions share the same `message.content` block schema.
    pub fn parse_session_file(path: &Path) -> Result<(ConversationMeta, Vec<Message>)> {
        let (mut meta, mut msgs) = ChatReader::parse_conversation_file(path)?;
        meta.harness = Harness::Droid;
        // Prefer the session_start title when available.
        if let Some(title) = read_session_title(path) {
            let preview = single_line(&title, 240);
            if !preview.is_empty() {
                meta.summary = Some(preview);
                meta.custom_title = Some(title);
            }
        }
        // Factory sessions store the model in a sibling settings.json; fill it
        // into assistant messages that did not carry one inline.
        if let Some(model) = read_session_model(path) {
            for m in msgs.iter_mut() {
                if m.model.is_none() && m.role == "assistant" {
                    m.model = Some(model.clone());
                }
            }
        }
        Ok((meta, msgs))
    }

    /// Render a Droid mission directory as a synthetic conversation.
    pub fn parse_mission(path: &Path) -> Result<(ConversationMeta, Vec<Message>)> {
        let id = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let state = load_mission_state(path);
        let cwd = state
            .as_ref()
            .and_then(|s| s.working_directory.clone())
            .or_else(|| read_working_directory_txt(path));
        let created_at = state
            .as_ref()
            .and_then(|s| s.created_at.as_deref())
            .and_then(parse_rfc3339_ms);

        let mut msgs = Vec::new();
        // Prefer the mission_accepted title for the summary; fall back to mission.md.
        let mut summary: Option<String> = read_mission_progress_title(path)
            .as_deref()
            .map(|s| single_line(s, 240));

        // Mission brief from mission.md (if present).
        let md_path = path.join("mission.md");
        if md_path.exists() {
            if let Ok(md) = fs::read_to_string(&md_path) {
                let trimmed = md.trim();
                if !trimmed.is_empty() {
                    if summary.is_none() {
                        summary = Some(single_line(trimmed, 240));
                    }
                    msgs.push(Message {
                        role: "user".into(),
                        content: format!("🚀 Mission Brief\n\n{}", trimmed),
                        model: None,
                    });
                }
            }
        }

        // Progress log entries.
        let log_path = path.join("progress_log.jsonl");
        if log_path.exists() {
            if let Ok(file) = fs::File::open(&log_path) {
                for line in BufReader::new(file)
                    .lines()
                    .map_while(std::result::Result::ok)
                {
                    let v: Value = match serde_json::from_str(&line) {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    if let Some(msg) = progress_event_to_message(&v) {
                        msgs.push(msg);
                    }
                }
            }
        }

        let meta = ConversationMeta {
            id,
            harness: Harness::Droid,
            path: cwd,
            created_at,
            file: path.to_path_buf(),
            summary,
            custom_title: None,
            updated_at: state
                .as_ref()
                .and_then(|s| s.updated_at.as_deref())
                .and_then(parse_rfc3339_ms),
            is_mission: true,
        };
        Ok((meta, msgs))
    }

    pub fn get_session_messages_by_id(&self, id: &str) -> Result<(ConversationMeta, Vec<Message>)> {
        let file = self
            .find_session_file(id)
            .ok_or_else(|| HistoryError::SessionNotFound(PathBuf::from(id)))?;
        Self::parse_session_file(&file)
    }

    pub fn get_mission_by_id(&self, id: &str) -> Result<(ConversationMeta, Vec<Message>)> {
        let dir = self.missions_root.join(id);
        if !dir.is_dir() {
            return Err(HistoryError::SessionNotFound(PathBuf::from(id)));
        }
        Self::parse_mission(&dir)
    }

    fn find_session_file(&self, id: &str) -> Option<PathBuf> {
        if !self.sessions_root.exists() {
            return None;
        }
        for entry in WalkDir::new(&self.sessions_root)
            .max_depth(2)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let path = entry.path();
            if path.is_file()
                && path.extension().and_then(|e| e.to_str()) == Some("jsonl")
                && path.file_stem().and_then(|s| s.to_str()) == Some(id)
            {
                return Some(path.to_path_buf());
            }
        }
        None
    }
}

impl Default for FactoryReader {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MissionState {
    #[serde(default)]
    working_directory: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
}

fn load_mission_state(dir: &Path) -> Option<MissionState> {
    let path = dir.join("state.json");
    let text = fs::read_to_string(&path).ok()?;
    serde_json::from_str(&text).ok()
}

fn read_working_directory_txt(dir: &Path) -> Option<String> {
    let path = dir.join("working_directory.txt");
    fs::read_to_string(&path).ok().map(|s| s.trim().to_string())
}

fn read_mission_progress_title(dir: &Path) -> Option<String> {
    let path = dir.join("progress_log.jsonl");
    let file = fs::File::open(&path).ok()?;
    for line in BufReader::new(file)
        .lines()
        .map_while(std::result::Result::ok)
    {
        let v: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if v.get("type").and_then(|x| x.as_str()) == Some("mission_accepted") {
            return v
                .get("title")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string());
        }
    }
    None
}

fn read_mission_md_summary(dir: &Path) -> Option<String> {
    let path = dir.join("mission.md");
    let md = fs::read_to_string(&path).ok()?;
    let first_line = md
        .lines()
        .find(|l| {
            let t = l.trim();
            !t.is_empty() && !t.starts_with('#')
        })
        .unwrap_or("");
    if first_line.is_empty() {
        None
    } else {
        Some(first_line.to_string())
    }
}

fn read_session_title(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    for line in BufReader::new(file)
        .lines()
        .map_while(std::result::Result::ok)
    {
        let v: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if v.get("type").and_then(|x| x.as_str()) == Some("session_start") {
            return v
                .get("title")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string());
        }
    }
    None
}

/// Read the model from a Factory session's sibling `<id>.settings.json` file.
fn read_session_model(session_jsonl: &Path) -> Option<String> {
    let stem = session_jsonl.file_stem()?.to_str()?;
    let settings = session_jsonl
        .parent()?
        .join(format!("{}.settings.json", stem));
    let text = fs::read_to_string(&settings).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    v.get("model")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string())
}

fn progress_event_to_message(v: &Value) -> Option<Message> {
    let t = v.get("type").and_then(|x| x.as_str())?;
    match t {
        "mission_accepted" => {
            let title = v.get("title").and_then(|x| x.as_str()).unwrap_or("");
            Some(Message {
                role: "user".into(),
                content: format!("✅ Mission accepted: {}", title),
                model: None,
            })
        }
        "mission_run_started" | "mission_resumed" => {
            let msg = v.get("message").and_then(|x| x.as_str()).unwrap_or(t);
            Some(Message {
                role: "assistant".into(),
                content: format!("▶ {}", msg),
                model: None,
            })
        }
        "mission_paused" => Some(Message {
            role: "assistant".into(),
            content: "⏸ Mission paused".into(),
            model: None,
        }),
        "worker_selected_feature" => {
            let feature = v.get("featureId").and_then(|x| x.as_str()).unwrap_or("");
            Some(Message {
                role: "tool".into(),
                content: format!("🎯 Selected feature: {}", feature),
                model: None,
            })
        }
        "worker_started" => {
            let feature = v.get("featureId").and_then(|x| x.as_str()).unwrap_or("");
            Some(Message {
                role: "tool".into(),
                content: format!("🚧 Worker started: {}", feature),
                model: None,
            })
        }
        "worker_completed" => {
            let feature = v.get("featureId").and_then(|x| x.as_str()).unwrap_or("");
            let state = v.get("successState").and_then(|x| x.as_str()).unwrap_or("");
            Some(Message {
                role: "tool".into(),
                content: format!("✅ Worker completed: {} ({})", feature, state),
                model: None,
            })
        }
        "worker_failed" => {
            let feature = v.get("featureId").and_then(|x| x.as_str()).unwrap_or("");
            let reason = v.get("reason").and_then(|x| x.as_str()).unwrap_or("");
            Some(Message {
                role: "tool".into(),
                content: format!("❌ Worker failed: {} — {}", feature, reason),
                model: None,
            })
        }
        "worker_paused" => Some(Message {
            role: "tool".into(),
            content: "⏸ Worker paused".into(),
            model: None,
        }),
        "handoff_items_dismissed" => {
            let count = v
                .get("dismissals")
                .and_then(|x| x.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            Some(Message {
                role: "tool".into(),
                content: format!("🗂 {} handoff item(s) dismissed", count),
                model: None,
            })
        }
        "milestone_validation_triggered" => {
            let milestone = v.get("milestone").and_then(|x| x.as_str()).unwrap_or("");
            Some(Message {
                role: "tool".into(),
                content: format!("🔬 Validation triggered: {}", milestone),
                model: None,
            })
        }
        _ => {
            let detail = v.get("message").and_then(|x| x.as_str()).unwrap_or("");
            if detail.is_empty() {
                None
            } else {
                Some(Message {
                    role: "tool".into(),
                    content: format!("{}: {}", t, detail),
                    model: None,
                })
            }
        }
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
    use tempfile::TempDir;

    #[test]
    fn parses_droid_session_via_claude_parser() {
        let tmp = TempDir::new().unwrap();
        let proj = tmp.path().join("-Users-test");
        fs::create_dir_all(&proj).unwrap();
        let file = proj.join("abc.jsonl");
        let mut f = fs::File::create(&file).unwrap();
        writeln!(
            f,
            r#"{{"type":"session_start","id":"abc","cwd":"/tmp","title":"My Droid Session"}}"#
        )
        .unwrap();
        writeln!(
            f,
            r#"{{"type":"message","id":"m1","timestamp":"2026-04-30T21:29:51.623Z","message":{{"role":"user","content":[{{"type":"text","text":"hello droid"}}]}}}}"#
        )
        .unwrap();
        writeln!(
            f,
            r#"{{"type":"message","id":"m2","timestamp":"2026-04-30T21:30:00.000Z","message":{{"role":"assistant","content":[{{"type":"text","text":"hi back"}}]}}}}"#
        )
        .unwrap();
        f.flush().unwrap();

        let (meta, msgs) = FactoryReader::parse_session_file(&file).unwrap();
        assert_eq!(meta.harness, Harness::Droid);
        assert_eq!(meta.custom_title.as_deref(), Some("My Droid Session"));
        assert_eq!(msgs.iter().filter(|m| m.role == "user").count(), 1);
        assert_eq!(msgs.iter().filter(|m| m.role == "assistant").count(), 1);
    }

    #[test]
    fn parses_mission_directory() {
        let tmp = TempDir::new().unwrap();
        let mission_dir = tmp.path().join("mission-uuid");
        fs::create_dir_all(&mission_dir).unwrap();
        fs::write(
            mission_dir.join("state.json"),
            r#"{"missionId":"mis_1","state":"completed","workingDirectory":"/tmp/proj","createdAt":"2026-04-22T08:38:49.342Z","updatedAt":"2026-04-22T22:50:14.357Z"}"#,
        )
        .unwrap();
        fs::write(
            mission_dir.join("mission.md"),
            "# Do the thing\n\nImplement feature X",
        )
        .unwrap();
        let mut log = fs::File::create(mission_dir.join("progress_log.jsonl")).unwrap();
        writeln!(
            log,
            r#"{{"timestamp":"2026-04-22T07:50:14.555Z","type":"mission_accepted","title":"Restore thing"}}"#
        )
        .unwrap();
        writeln!(
            log,
            r#"{{"timestamp":"2026-04-22T08:38:49.343Z","type":"mission_run_started","message":"Starting"}}"#
        )
        .unwrap();
        log.flush().unwrap();

        let (meta, msgs) = FactoryReader::parse_mission(&mission_dir).unwrap();
        assert_eq!(meta.harness, Harness::Droid);
        assert!(meta.is_mission);
        assert_eq!(meta.path.as_deref(), Some("/tmp/proj"));
        assert!(meta.summary.as_deref().unwrap().contains("Restore thing"));
        assert!(!msgs.is_empty());
    }
}
