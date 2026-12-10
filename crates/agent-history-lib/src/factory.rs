//! Reader for Factory Droid history (`~/.factory`): interactive sessions and missions.

use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

use crate::error::{HistoryError, Result};
use crate::formatting::{parse_rfc3339_ms, single_line};
use crate::harness::Harness;
use crate::reader::{line_timestamp, ChatReader, ConversationMeta};
use crate::session::SessionKind;
use crate::transcript::{ChildRef, Part, Role, ToolKind, Transcript, TranscriptBuilder, TurnMeta};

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

    /// Top-level sessions. A sub-agent or mission worker names the session
    /// that started it and is a Child Session of it, unless that session is
    /// gone.
    pub fn list_sessions(&self) -> Result<Vec<ConversationMeta>> {
        if !self.sessions_root.exists() {
            return Ok(vec![]);
        }
        let mut list: Vec<(ConversationMeta, Option<String>)> = Vec::new();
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
            let mut calling: Option<String> = None;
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
                        if calling.is_none() {
                            calling = v
                                .get("callingSessionId")
                                .and_then(|x| x.as_str())
                                .filter(|parent| !parent.is_empty())
                                .map(str::to_string);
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
            let meta = ConversationMeta {
                id,
                harness: Harness::Droid,
                path: cwd,
                created_at,
                file: path.to_path_buf(),
                summary,
                custom_title: title,
                updated_at: None,
                kind: SessionKind::File,
                archived: false,
                git_branch: None,
                model: None,
            };
            list.push((meta, calling));
        }
        let ids: HashSet<String> = list.iter().map(|(meta, _)| meta.id.clone()).collect();
        Ok(list
            .into_iter()
            .filter(|(_, calling)| calling.as_ref().is_none_or(|parent| !ids.contains(parent)))
            .map(|(meta, _)| meta)
            .collect())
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
                kind: SessionKind::FactoryMission,
                archived: false,
                git_branch: None,
                model: None,
            });
        }
        Ok(list)
    }

    /// Parse a Droid session file. Reuses the Claude Code block parser since
    /// Droid sessions share the same `message.content` block schema.
    pub fn parse_session_file(path: &Path) -> Result<(ConversationMeta, Transcript)> {
        let (mut meta, mut transcript) = ChatReader::parse_conversation_file(path)?;
        meta.harness = Harness::Droid;
        // Prefer the session_start title when available.
        if let Some(title) = read_session_title(path) {
            let preview = single_line(&title, 240);
            if !preview.is_empty() {
                meta.summary = Some(preview);
                meta.custom_title = Some(title);
            }
        }
        apply_session_model(path, &mut transcript);
        link_children(path, &mut transcript);
        Ok((meta, transcript))
    }

    /// Render a Droid mission directory as a synthetic conversation.
    pub fn parse_mission(path: &Path) -> Result<(ConversationMeta, Transcript)> {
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

        let mut builder = TranscriptBuilder::new();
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
                    builder.push(
                        "mission-brief",
                        Role::User,
                        TurnMeta::default(),
                        Part::Text {
                            key: "mission-brief".into(),
                            text: trimmed.to_string(),
                        },
                    );
                }
            }
        }

        // Progress log entries.
        let log_path = path.join("progress_log.jsonl");
        if log_path.exists() {
            if let Ok(file) = fs::File::open(&log_path) {
                for (index, line) in BufReader::new(file)
                    .lines()
                    .map_while(std::result::Result::ok)
                    .enumerate()
                {
                    let v: Value = match serde_json::from_str(&line) {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    if let Some((role, text)) = progress_event_text(&v) {
                        let key = format!("progress-{index}");
                        let meta = TurnMeta {
                            model: None,
                            timestamp_ms: line_timestamp(&v),
                        };
                        let part = match role {
                            Role::User => Part::Text {
                                key: key.clone(),
                                text,
                            },
                            Role::Assistant => Part::Notice {
                                key: key.clone(),
                                text,
                            },
                        };
                        builder.push(&key, role, meta, part);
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
            kind: SessionKind::FactoryMission,
            archived: false,
            git_branch: None,
            model: None,
        };
        Ok((meta, builder.finish()))
    }

    pub fn get_session_transcript_by_id(&self, id: &str) -> Result<(ConversationMeta, Transcript)> {
        let file = self
            .find_session_file(id)
            .ok_or_else(|| HistoryError::SessionNotFound(PathBuf::from(id)))?;
        Self::parse_session_file(&file)
    }

    pub fn get_mission_by_id(&self, id: &str) -> Result<(ConversationMeta, Transcript)> {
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

/// Factory sessions store the model in a sibling settings.json; fill it into
/// assistant Turns that did not carry one inline.
pub(crate) fn apply_session_model(session_jsonl: &Path, transcript: &mut Transcript) {
    if let Some(model) = read_session_model(session_jsonl) {
        for turn in transcript.turns.iter_mut() {
            if turn.model.is_none() && turn.role == Role::Assistant {
                turn.model = Some(model.clone());
            }
        }
    }
}

/// Droid's `Task` results start with `session_id: <id>`, the sub-agent
/// session it ran: link the call to that Child Session and drop the line
/// from the output shown.
fn link_children(session_jsonl: &Path, transcript: &mut Transcript) {
    let calls = transcript
        .turns
        .iter_mut()
        .flat_map(|turn| turn.parts.iter_mut())
        .filter_map(|part| match part {
            Part::ToolCall(call) if call.kind == ToolKind::SubAgent && call.child.is_none() => {
                Some(call)
            }
            _ => None,
        });
    for call in calls {
        let Some(output) = call.output.as_deref() else {
            continue;
        };
        let (first, rest) = output.split_once('\n').unwrap_or((output, ""));
        let Some(id) = first
            .strip_prefix("session_id:")
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        call.child = Some(ChildRef {
            id: id.to_string(),
            file: find_session_file(session_jsonl, id),
        });
        call.output = Some(rest.trim_start_matches('\n').to_string());
    }
}

/// A sub-agent usually runs in its parent's directory; one started in
/// another working directory lives under that directory's folder.
fn find_session_file(beside: &Path, id: &str) -> Option<PathBuf> {
    let name = format!("{id}.jsonl");
    let sibling = beside.with_file_name(&name);
    if sibling.exists() {
        return Some(sibling);
    }
    fs::read_dir(beside.parent()?.parent()?)
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path().join(&name))
        .find(|candidate| candidate.exists())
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

/// A mission progress-log event as a Transcript entry: the accepted mission is
/// the user's request; everything else is a Notice from the agent side.
fn progress_event_text(v: &Value) -> Option<(Role, String)> {
    let t = v.get("type").and_then(|x| x.as_str())?;
    let field = |key: &str| v.get(key).and_then(|x| x.as_str()).unwrap_or("");
    let notice = |text: String| Some((Role::Assistant, text));
    match t {
        "mission_accepted" => Some((Role::User, format!("Mission accepted: {}", field("title")))),
        "mission_run_started" | "mission_resumed" => notice(
            v.get("message")
                .and_then(|x| x.as_str())
                .unwrap_or(t)
                .to_string(),
        ),
        "mission_paused" => notice("Mission paused".into()),
        "worker_selected_feature" => notice(format!("Selected feature: {}", field("featureId"))),
        "worker_started" => notice(format!("Worker started: {}", field("featureId"))),
        "worker_completed" => notice(format!(
            "Worker completed: {} ({})",
            field("featureId"),
            field("successState")
        )),
        "worker_failed" => notice(format!(
            "Worker failed: {} — {}",
            field("featureId"),
            field("reason")
        )),
        "worker_paused" => notice("Worker paused".into()),
        "handoff_items_dismissed" => {
            let count = v
                .get("dismissals")
                .and_then(|x| x.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            notice(format!("{count} handoff item(s) dismissed"))
        }
        "milestone_validation_triggered" => {
            notice(format!("Validation triggered: {}", field("milestone")))
        }
        _ => {
            let detail = field("message");
            (!detail.is_empty()).then(|| (Role::Assistant, format!("{t}: {detail}")))
        }
    }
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

        let (meta, transcript) = FactoryReader::parse_session_file(&file).unwrap();
        assert_eq!(meta.harness, Harness::Droid);
        assert_eq!(meta.custom_title.as_deref(), Some("My Droid Session"));
        let roles: Vec<Role> = transcript.turns.iter().map(|turn| turn.role).collect();
        assert_eq!(roles, vec![Role::User, Role::Assistant]);
    }

    fn write_lines(file: &Path, lines: &[&str]) {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, lines.join("\n") + "\n").unwrap();
    }

    #[test]
    fn sub_agents_are_child_sessions_of_the_session_that_started_them() {
        let tmp = TempDir::new().unwrap();
        let sessions = tmp.path().join("sessions");
        let parent = sessions.join("-work-api").join("parent.jsonl");
        write_lines(
            &parent,
            &[
                r#"{"type":"session_start","id":"parent","cwd":"/work/api","title":"Fix retries"}"#,
                r#"{"type":"message","id":"m1","timestamp":"2026-04-30T21:29:51.623Z","message":{"role":"user","content":[{"type":"text","text":"Fix the retries"}]}}"#,
                r#"{"type":"message","id":"m2","timestamp":"2026-04-30T21:30:00.000Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"call_1","name":"Task","input":{"subagent_type":"worker","description":"Explore retries","prompt":"Look"}},{"type":"tool_use","id":"call_2","name":"Task","input":{"subagent_type":"worker","description":"Elsewhere","prompt":"Look"}}]}}"#,
                r#"{"type":"message","id":"m3","timestamp":"2026-04-30T21:31:00.000Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"call_1","content":"session_id: child\n# Findings\nBackoff is fixed."},{"type":"tool_result","tool_use_id":"call_2","content":"session_id: elsewhere\nDone."}]}}"#,
            ],
        );
        write_lines(
            &sessions.join("-work-api").join("child.jsonl"),
            &[
                r#"{"type":"session_start","id":"child","cwd":"/work/api","title":"Worker: Explore retries","callingSessionId":"parent","callingToolUseId":"call_1"}"#,
            ],
        );
        let elsewhere = sessions.join("-work-web").join("elsewhere.jsonl");
        write_lines(
            &elsewhere,
            &[
                r#"{"type":"session_start","id":"elsewhere","cwd":"/work/web","title":"Worker: Elsewhere","callingSessionId":"parent"}"#,
            ],
        );
        write_lines(
            &sessions.join("-work-api").join("orphan.jsonl"),
            &[
                r#"{"type":"session_start","id":"orphan","cwd":"/work/api","title":"Worker: parent gone","callingSessionId":"deleted"}"#,
            ],
        );

        let mut listed: Vec<String> = FactoryReader::with_root(tmp.path().to_path_buf())
            .list_sessions()
            .unwrap()
            .into_iter()
            .map(|meta| meta.id)
            .collect();
        listed.sort();
        assert_eq!(
            listed,
            ["orphan", "parent"],
            "children are reached through their parent"
        );

        let (_, transcript) = FactoryReader::parse_session_file(&parent).unwrap();
        let calls: Vec<&crate::transcript::ToolCall> = transcript
            .turns
            .iter()
            .flat_map(|turn| turn.parts.iter().filter_map(Part::as_tool_call))
            .collect();
        let child = calls[0].child.as_ref().expect("linked to its child");
        assert_eq!(child.id, "child");
        assert_eq!(
            child.file.as_deref(),
            Some(sessions.join("-work-api").join("child.jsonl").as_path())
        );
        assert_eq!(
            calls[0].output.as_deref(),
            Some("# Findings\nBackoff is fixed.")
        );
        assert_eq!(
            calls[1]
                .child
                .as_ref()
                .and_then(|child| child.file.as_deref()),
            Some(elsewhere.as_path()),
            "found in another working directory's folder"
        );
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

        let (meta, transcript) = FactoryReader::parse_mission(&mission_dir).unwrap();
        assert_eq!(meta.harness, Harness::Droid);
        assert_eq!(meta.kind, SessionKind::FactoryMission);
        assert_eq!(meta.path.as_deref(), Some("/tmp/proj"));
        assert!(meta.summary.as_deref().unwrap().contains("Restore thing"));
        assert!(!transcript.turns.is_empty());
    }
}
