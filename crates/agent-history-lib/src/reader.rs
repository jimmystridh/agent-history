use once_cell::sync::Lazy;
use serde_json::Value;
use std::cmp::Ordering;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

use crate::claude_parse::parse_claude_file;
use crate::error::{HistoryError, Result};
use crate::harness::Harness;
use crate::session::{SessionKind, SessionLocator};
use crate::transcript::Transcript;

static HOME_DIR: Lazy<Option<PathBuf>> = Lazy::new(dirs::home_dir);

#[derive(Debug, Clone)]
pub struct ConversationMeta {
    pub id: String,
    pub harness: Harness,
    pub path: Option<String>,
    pub created_at: Option<i64>,
    /// Last-known updated time (last message time). Populated eagerly for
    /// SQLite/directory-backed harnesses; `None` for JSONL harnesses where it
    /// is computed lazily by scanning the file.
    pub updated_at: Option<i64>,
    pub file: PathBuf,
    pub summary: Option<String>,
    pub custom_title: Option<String>,
    pub git_branch: Option<String>,
    pub model: Option<String>,
    pub kind: SessionKind,
    /// Whether its Harness keeps it archived. Set by the archive listing for
    /// every Harness, and by Antigravity's reader from the conversation's
    /// own annotation.
    pub archived: bool,
}

impl ConversationMeta {
    /// What to call the Session: the name given to it, else its summary.
    pub fn title(&self) -> Option<&str> {
        self.custom_title
            .as_deref()
            .or(self.summary.as_deref())
            .filter(|title| !title.trim().is_empty())
    }

    pub fn locator(&self) -> SessionLocator {
        if self.kind == SessionKind::FactoryMission {
            SessionLocator::factory_mission(self.id.clone(), self.file.clone())
        } else {
            SessionLocator::file_session(self.id.clone(), self.harness, self.file.clone())
        }
    }
}

fn parse_epoch(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .map(|x| if x < 2_000_000_000 { x * 1000 } else { x }),
        Value::String(s) => chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|dt| dt.timestamp_millis())
            .or_else(|| {
                chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
                    .ok()
                    .map(|ndt| ndt.and_utc().timestamp_millis())
            })
            .or_else(|| {
                chrono::DateTime::parse_from_rfc2822(s)
                    .ok()
                    .map(|dt| dt.timestamp_millis())
            }),
        _ => None,
    }
}

fn extract_metadata_fields(val: &Value) -> (Option<String>, Option<i64>) {
    let cwd = val
        .get("cwd")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string())
        .or_else(|| {
            val.get("workspace")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string())
        })
        .or_else(|| {
            val.get("path")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string())
        });
    let created_at = ["timestamp", "createdAt", "created_at", "created"]
        .iter()
        .filter_map(|k| val.get(*k))
        .filter_map(parse_epoch)
        .min();
    (cwd, created_at)
}

/// Extract the most representative timestamp from a JSONL line.
/// Checks the top-level object first, then the nested `message` object,
/// so it works across Claude Code, Codex, and Droid session formats.
pub fn line_timestamp(v: &Value) -> Option<i64> {
    const KEYS: [&str; 7] = [
        "createdAt",
        "created_at",
        "created",
        "timestamp",
        "ts",
        "time",
        "date",
    ];
    let top = KEYS
        .iter()
        .filter_map(|k| v.get(*k))
        .filter_map(parse_epoch);
    let nested = v
        .get("message")
        .map(|m| {
            KEYS.iter()
                .filter_map(|k| m.get(*k))
                .filter_map(parse_epoch)
        })
        .into_iter()
        .flatten();
    top.chain(nested).max()
}
fn home_dir() -> Option<PathBuf> {
    HOME_DIR.clone()
}

pub fn short_path(p: &str) -> String {
    if let Some(home) = home_dir() {
        if let Some(home_str) = home.to_str() {
            let norm_home = home_str.replace('\\', "/");
            let norm_p = p.replace('\\', "/");
            if norm_p == norm_home {
                return "~".into();
            }
            if let Some(rest) = norm_p.strip_prefix(&(norm_home.clone() + "/")) {
                return format!("~{}{}", "/", rest);
            }
        }
    }
    p.into()
}

pub struct ChatReader {
    projects_root: PathBuf,
}

impl ChatReader {
    pub fn new() -> Self {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from(""));
        let projects = home.join(".claude").join("projects");
        Self {
            projects_root: projects,
        }
    }

    pub fn with_projects_dir(dir: PathBuf) -> Self {
        Self { projects_root: dir }
    }

    pub fn projects_dir(&self) -> &Path {
        &self.projects_root
    }

    pub fn list_conversations(&self) -> Result<Vec<ConversationMeta>> {
        let projects = self.projects_root.clone();
        if !projects.exists() {
            return Ok(vec![]);
        }
        let mut list = Vec::new();
        for entry in WalkDir::new(&projects)
            .max_depth(2)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                let id = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                if id.is_empty() {
                    continue;
                }
                if id.starts_with("agent-") {
                    continue;
                }
                let (summary, custom_title, cwd, created_at, has_conversation_data) =
                    if let Ok(file) = File::open(path) {
                        let reader = BufReader::new(file);
                        let mut summary: Option<String> = None;
                        let mut custom_title: Option<String> = None;
                        let mut cwd = None;
                        let mut created_at = None;
                        let mut has_conversation_data = false;
                        let mut line_count = 0usize;

                        for line_str in reader.lines().map_while(std::result::Result::ok) {
                            line_count += 1;
                            // Listing only needs the head of the file; full previews
                            // are loaded lazily by the first-message worker.
                            if line_count > 50 {
                                break;
                            }
                            if let Ok(v) = serde_json::from_str::<Value>(&line_str) {
                                if v.get("message").is_some()
                                    || v.get("role").is_some()
                                    || v.get("content").is_some()
                                    || v.get("toolUseResult").is_some()
                                {
                                    has_conversation_data = true;
                                }
                                if let Some(t) = v.get("type").and_then(|x| x.as_str()) {
                                    if t == "summary" && summary.is_none() {
                                        summary = v
                                            .get("summary")
                                            .and_then(|x| x.as_str())
                                            .map(|s| s.to_string());
                                    }
                                    if t == "custom-title" {
                                        custom_title = v
                                            .get("customTitle")
                                            .and_then(|x| x.as_str())
                                            .map(|s| s.to_string());
                                    }
                                    if matches!(
                                        t,
                                        "user"
                                            | "assistant"
                                            | "message_start"
                                            | "message_stop"
                                            | "content_block_start"
                                            | "content_block_delta"
                                    ) {
                                        has_conversation_data = true;
                                    }
                                }

                                if cwd.is_none() || created_at.is_none() {
                                    let (maybe_cwd, maybe_created) = extract_metadata_fields(&v);
                                    if cwd.is_none() {
                                        cwd = maybe_cwd;
                                    }
                                    if created_at.is_none() {
                                        created_at = maybe_created;
                                    }
                                }
                            }
                        }
                        (
                            summary,
                            custom_title,
                            cwd,
                            created_at,
                            has_conversation_data,
                        )
                    } else {
                        (None, None, None, None, false)
                    };

                // Ignore empty/corrupt stub files that don't contain conversation content.
                if !has_conversation_data
                    && summary.is_none()
                    && custom_title.is_none()
                    && cwd.is_none()
                    && created_at.is_none()
                {
                    continue;
                }
                list.push(ConversationMeta {
                    id,
                    harness: Harness::Claude,
                    path: cwd,
                    created_at,
                    file: path.to_path_buf(),
                    summary,
                    custom_title,
                    updated_at: None,
                    kind: SessionKind::File,
                    archived: false,
                    git_branch: None,
                    model: None,
                });
            }
        }
        Ok(list)
    }

    pub fn get_transcript_by_id(&self, id: &str) -> Result<(ConversationMeta, Transcript)> {
        let projects = self.projects_root.clone();
        let mut found: Option<PathBuf> = None;
        for entry in WalkDir::new(&projects)
            .max_depth(2)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let path = entry.path();
            if path.is_file()
                && path.extension().and_then(|e| e.to_str()) == Some("jsonl")
                && path.file_stem().and_then(|s| s.to_str()) == Some(id)
            {
                found = Some(path.to_path_buf());
                break;
            }
        }
        let file = found.ok_or_else(|| HistoryError::SessionNotFound(PathBuf::from(id)))?;
        Self::parse_conversation_file(&file)
    }

    pub fn get_transcript_by_path<P: AsRef<Path>>(
        &self,
        path: P,
    ) -> Result<(ConversationMeta, Transcript)> {
        Self::parse_conversation_file(path.as_ref())
    }

    pub fn parse_conversation_file(path: &Path) -> Result<(ConversationMeta, Transcript)> {
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| HistoryError::InvalidPath(path.to_path_buf()))?
            .to_string();
        let (header, transcript) = parse_claude_file(path)?;
        let summary = header.summary.or(header.ai_title).or_else(|| {
            transcript
                .last_assistant_text()
                .map(|text| text.to_string())
        });
        let meta = ConversationMeta {
            id,
            harness: Harness::Claude,
            path: header.cwd,
            created_at: header.created_at,
            file: path.to_path_buf(),
            summary,
            custom_title: header.custom_title,
            updated_at: None,
            kind: SessionKind::File,
            archived: false,
            git_branch: None,
            model: None,
        };
        Ok((meta, transcript))
    }

    pub fn earliest_message_time_ms<P: AsRef<Path>>(file: P) -> Option<i64> {
        scan_message_time(file, i64::min)
    }

    pub fn latest_message_time_ms<P: AsRef<Path>>(file: P) -> Option<i64> {
        scan_message_time(file, i64::max)
    }
}

fn scan_message_time<P: AsRef<Path>>(file: P, choose: impl Fn(i64, i64) -> i64) -> Option<i64> {
    let f = File::open(file).ok()?;
    let mut best: Option<i64> = None;
    for line in BufReader::new(f).lines().map_while(std::result::Result::ok) {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(timestamp) = line_timestamp(&v) else {
            continue;
        };
        best = Some(match best {
            Some(current) => choose(current, timestamp),
            None => timestamp,
        });
    }
    best
}

impl Default for ChatReader {
    fn default() -> Self {
        Self::new()
    }
}

pub fn sort_conversations_by_earliest(convos: &mut [ConversationMeta]) {
    convos.sort_by(|a, b| {
        let ta = ChatReader::earliest_message_time_ms(&a.file);
        let tb = ChatReader::earliest_message_time_ms(&b.file);
        match (ta, tb) {
            (Some(x), Some(y)) => x.cmp(&y),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;
    use tempfile::{Builder, TempDir};

    fn write_jsonl(lines: &[&str]) -> tempfile::NamedTempFile {
        let mut file = Builder::new()
            .prefix("cc-history-test-")
            .suffix(".jsonl")
            .tempfile()
            .expect("create temp jsonl");
        for line in lines {
            writeln!(file, "{}", line).expect("write jsonl line");
        }
        file.flush().expect("flush temp file");
        file
    }

    #[test]
    fn list_conversations_skips_empty_stub_files() {
        let temp_dir = TempDir::new().expect("create temp dir");
        let project_dir = temp_dir.path().join("project-a");
        fs::create_dir_all(&project_dir).expect("create project dir");

        fs::write(project_dir.join("empty.jsonl"), "").expect("write empty file");
        fs::write(project_dir.join("junk.jsonl"), "not-json\n").expect("write junk file");
        fs::write(
            project_dir.join("valid.jsonl"),
            "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hello\"}}\n",
        )
        .expect("write valid file");

        let reader = ChatReader::with_projects_dir(temp_dir.path().to_path_buf());
        let conversations = reader.list_conversations().expect("list conversations");
        let ids: Vec<String> = conversations.iter().map(|c| c.id.clone()).collect();

        assert!(
            ids.contains(&"valid".to_string()),
            "expected valid conversation to be listed"
        );
        assert!(
            !ids.contains(&"empty".to_string()),
            "expected empty stub to be skipped"
        );
        assert!(
            !ids.contains(&"junk".to_string()),
            "expected corrupt stub to be skipped"
        );
    }

    #[test]
    fn timestamp_scans_skip_malformed_jsonl_lines() {
        let file = write_jsonl(&["not-json", r#"{"timestamp":1}"#, "{", r#"{"timestamp":3}"#]);

        assert_eq!(
            ChatReader::earliest_message_time_ms(file.path()),
            Some(1000)
        );
        assert_eq!(ChatReader::latest_message_time_ms(file.path()), Some(3000));
    }
}
