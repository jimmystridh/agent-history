use chrono::{SecondsFormat, TimeZone, Utc};
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::claude_desktop::{ClaudeDesktop, NewCodeSession};
use crate::codex_store::CodexHome;
use crate::codex_write::{register_thread, NewThread};
use crate::error::{HistoryError, Result};
use crate::formatting::single_line;
use crate::harness::Harness;
use crate::paths::encode_path_to_dir_name;
use crate::reader::ConversationMeta;
use crate::session::SessionKind;
use crate::transcript::{Part, Role, Transcript};
use crate::writer::generate_uuid;

/// `cli_version` stamped into transferred Codex `session_meta` records. Codex
/// stores this verbatim in its thread index; it only needs to be a valid
/// version string for the rollout to deserialize and become resumable.
const CODEX_SESSION_CLI_VERSION: &str = "0.141.0";

#[derive(Debug, Clone)]
pub struct TransferRoots {
    pub claude_projects_dir: PathBuf,
    pub codex_sessions_dir: PathBuf,
    pub droid_sessions_dir: PathBuf,
    /// The Claude desktop app's folder, for copies into its Code tab.
    pub claude_desktop_dir: PathBuf,
}

impl TransferRoots {
    pub fn discover() -> Self {
        Self::from(&crate::unified::HistoryRoots::discover())
    }
}

impl From<&crate::unified::HistoryRoots> for TransferRoots {
    fn from(roots: &crate::unified::HistoryRoots) -> Self {
        Self {
            claude_projects_dir: roots.claude_projects.clone(),
            codex_sessions_dir: roots.codex_home.join("sessions"),
            droid_sessions_dir: roots.factory_home.join("sessions"),
            claude_desktop_dir: roots.claude_desktop.clone(),
        }
    }
}

/// Where a copy of a Session goes. Claude Code has two: its terminal history
/// (`~/.claude/projects`) and the Claude desktop app's Code tab, which shows
/// a session from that same history only once it has its own record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Destination {
    ClaudeTerminal,
    ClaudeDesktop,
    Codex,
    Droid,
}

impl Destination {
    pub const ALL: [Self; 4] = [
        Self::ClaudeTerminal,
        Self::ClaudeDesktop,
        Self::Codex,
        Self::Droid,
    ];

    pub fn harness(self) -> Harness {
        match self {
            Self::ClaudeTerminal | Self::ClaudeDesktop => Harness::Claude,
            Self::Codex => Harness::Codex,
            Self::Droid => Harness::Droid,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeTerminal => "Claude Code (terminal)",
            Self::ClaudeDesktop => "Claude Code (desktop app)",
            Self::Codex => "Codex",
            Self::Droid => "Droid",
        }
    }

    /// A stable name for menus, settings and the CLI.
    pub fn setting(self) -> &'static str {
        match self {
            Self::ClaudeTerminal => "claude",
            Self::ClaudeDesktop => "claude-desktop",
            Self::Codex => "codex",
            Self::Droid => "droid",
        }
    }

    pub fn from_setting(setting: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|dest| dest.setting() == setting)
    }

    /// Where `meta` already is, if it is somewhere a copy could go.
    pub fn of(meta: &ConversationMeta) -> Option<Self> {
        Self::of_session(meta.harness, meta.kind)
    }

    /// Where a Session of `harness` and `kind` already is.
    pub fn of_session(harness: Harness, kind: SessionKind) -> Option<Self> {
        match (harness, kind) {
            (Harness::Claude, SessionKind::ClaudeDesktop) => Some(Self::ClaudeDesktop),
            (Harness::Claude, SessionKind::Cowork) => None,
            (Harness::Claude, _) => Some(Self::ClaudeTerminal),
            (Harness::Codex, _) => Some(Self::Codex),
            (Harness::Droid, _) => Some(Self::Droid),
            (Harness::Opencode | Harness::Antigravity, _) => None,
        }
    }

    /// The places a copy of `meta` can go: everywhere but where it is.
    pub fn offered_for(meta: &ConversationMeta) -> Vec<Self> {
        Self::offered(meta.harness, meta.kind)
    }

    /// The places a copy of a Session of `harness` and `kind` can go.
    pub fn offered(harness: Harness, kind: SessionKind) -> Vec<Self> {
        let here = Self::of_session(harness, kind);
        Self::ALL
            .into_iter()
            .filter(|dest| Some(*dest) != here)
            .collect()
    }
}

/// Copies `meta` to `destination` as a new Session; a copy into the desktop
/// app is a Claude Code copy that the app's Code tab also lists.
pub fn copy_session(
    meta: &ConversationMeta,
    transcript: &Transcript,
    destination: Destination,
    roots: &TransferRoots,
) -> Result<TransferResult> {
    if Destination::of(meta) == Some(destination) {
        return Err(HistoryError::InvalidTransfer(format!(
            "the session is already in {}",
            destination.label()
        )));
    }
    if destination == Destination::ClaudeDesktop
        && !meta
            .path
            .as_deref()
            .is_some_and(|path| Path::new(path).is_dir())
    {
        return Err(HistoryError::InvalidTransfer(
            "the Claude desktop app needs the session's folder, and it isn't there".into(),
        ));
    }
    let result = write_copy(meta, transcript, destination.harness(), roots)?;
    if destination == Destination::ClaudeDesktop {
        let desktop = ClaudeDesktop::at(roots.claude_desktop_dir.clone());
        let now = Utc::now().timestamp_millis();
        let title = meta
            .title()
            .map(|title| single_line(title, 120))
            .unwrap_or_else(|| format!("Copied from {}", meta.harness.label()));
        let added = desktop.add_code_session(&NewCodeSession {
            cli_session_id: &result.new_id,
            cwd: meta.path.as_deref().unwrap_or_default(),
            title: &title,
            model: meta.model.as_deref(),
            created_ms: meta.created_at.unwrap_or(now),
            updated_ms: now,
        });
        if let Err(error) = added {
            let _ = fs::remove_file(&result.new_path);
            return Err(error);
        }
    }
    Ok(result)
}

impl Default for TransferRoots {
    fn default() -> Self {
        Self::discover()
    }
}

#[derive(Debug, Clone)]
pub struct TransferResult {
    pub original_id: String,
    pub new_id: String,
    pub source_harness: Harness,
    pub target_harness: Harness,
    pub original_path: PathBuf,
    pub new_path: PathBuf,
    pub message_count: usize,
}

pub fn transfer_session(
    meta: &ConversationMeta,
    transcript: &Transcript,
    target_harness: Harness,
) -> Result<TransferResult> {
    transfer_session_with_roots(meta, transcript, target_harness, &TransferRoots::discover())
}

pub fn transfer_session_with_roots(
    meta: &ConversationMeta,
    transcript: &Transcript,
    target_harness: Harness,
    roots: &TransferRoots,
) -> Result<TransferResult> {
    if meta.harness == target_harness {
        return Err(HistoryError::InvalidTransfer(format!(
            "source session is already a {} session",
            target_harness.label()
        )));
    }
    write_copy(meta, transcript, target_harness, roots)
}

fn write_copy(
    meta: &ConversationMeta,
    transcript: &Transcript,
    target_harness: Harness,
    roots: &TransferRoots,
) -> Result<TransferResult> {
    if matches!(target_harness, Harness::Opencode | Harness::Antigravity) {
        return Err(HistoryError::InvalidTransfer(format!(
            "transferring into {} is not supported because its history is SQLite-backed",
            target_harness.label()
        )));
    }

    let messages = entries_from_transcript(transcript);
    let messages = messages.as_slice();
    if messages.is_empty() {
        return Err(HistoryError::InvalidTransfer(
            "cannot transfer a session with no messages".to_string(),
        ));
    }

    let new_id = generate_uuid();
    let cwd = meta.path.as_deref().unwrap_or("agent-history-transfer");
    let created_ms = meta
        .created_at
        .unwrap_or_else(|| Utc::now().timestamp_millis());
    let summary = transfer_summary(meta, messages);
    let new_path = target_path(&new_id, cwd, created_ms, target_harness, roots)?;

    if let Some(parent) = new_path.parent() {
        fs::create_dir_all(parent)?;
    }
    if new_path.exists() {
        return Err(HistoryError::DestinationExists(new_path));
    }

    let mut file = File::create(&new_path)?;
    let written = match target_harness {
        Harness::Claude => write_claude_jsonl(&mut file, &new_id, cwd, created_ms, messages),
        Harness::Codex => write_codex_jsonl(&mut file, &new_id, cwd, created_ms, messages),
        Harness::Droid => {
            write_droid_jsonl(&mut file, &new_id, cwd, created_ms, &summary, messages)
        }
        Harness::Opencode | Harness::Antigravity => {
            unreachable!("SQLite-backed targets are rejected above")
        }
    }
    .and_then(|()| {
        if target_harness != Harness::Codex {
            return Ok(());
        }
        list_in_codex(
            meta, &new_id, &new_path, cwd, created_ms, &summary, messages, roots,
        )
    });
    if let Err(error) = written {
        drop(file);
        let _ = fs::remove_file(&new_path);
        return Err(error);
    }

    Ok(TransferResult {
        original_id: meta.id.clone(),
        new_id,
        source_harness: meta.harness,
        target_harness,
        original_path: meta.file.clone(),
        new_path,
        message_count: messages.len(),
    })
}

/// Codex's apps list threads from its state database, which Codex fills in
/// only when it resumes a thread; a copy is added there straight away. A
/// Codex that has never run has no database yet and finds the rollout itself.
#[allow(clippy::too_many_arguments)]
fn list_in_codex(
    meta: &ConversationMeta,
    new_id: &str,
    rollout: &Path,
    cwd: &str,
    created_ms: i64,
    summary: &str,
    messages: &[Entry],
    roots: &TransferRoots,
) -> Result<()> {
    let Some(home) = roots.codex_sessions_dir.parent().map(Path::to_path_buf) else {
        return Ok(());
    };
    let home = CodexHome::at(home);
    if !home.state_db().exists() {
        return Ok(());
    }
    let first_user_message = messages
        .iter()
        .find(|message| message.role == Role::User)
        .map(|message| message.content.as_str())
        .unwrap_or(summary);
    let title = meta.title().map(|title| single_line(title, 120));
    register_thread(
        &home,
        &NewThread {
            id: new_id,
            rollout,
            cwd,
            title: title.as_deref().unwrap_or(summary),
            first_user_message,
            created_ms,
            updated_ms: message_time(created_ms, messages.len()),
        },
    )
}

fn target_path(
    new_id: &str,
    cwd: &str,
    created_ms: i64,
    target_harness: Harness,
    roots: &TransferRoots,
) -> Result<PathBuf> {
    match target_harness {
        Harness::Claude => Ok(roots
            .claude_projects_dir
            .join(encode_path_to_dir_name(cwd))
            .join(format!("{new_id}.jsonl"))),
        Harness::Codex => {
            let dt = timestamp(created_ms);
            let day_dir = roots
                .codex_sessions_dir
                .join(dt.format("%Y").to_string())
                .join(dt.format("%m").to_string())
                .join(dt.format("%d").to_string());
            let filename_time = dt.format("%Y-%m-%dT%H-%M-%S").to_string();
            Ok(day_dir.join(format!("rollout-{filename_time}-{new_id}.jsonl")))
        }
        Harness::Droid => Ok(roots
            .droid_sessions_dir
            .join(encode_path_to_dir_name(cwd))
            .join(format!("{new_id}.jsonl"))),
        Harness::Opencode | Harness::Antigravity => Err(HistoryError::InvalidTransfer(format!(
            "transferring into {} is not supported",
            target_harness.label()
        ))),
    }
}

fn write_claude_jsonl(
    file: &mut File,
    new_id: &str,
    cwd: &str,
    created_ms: i64,
    messages: &[Entry],
) -> Result<()> {
    let mut parent_uuid: Option<String> = None;
    for (index, message) in messages.iter().enumerate() {
        let uuid = generate_uuid();
        let role = role_name(message.role);
        let body = claude_message_body(message, role, &uuid);

        write_line(
            file,
            json!({
                "parentUuid": parent_uuid,
                "isSidechain": false,
                "userType": "external",
                "cwd": cwd,
                "sessionId": new_id,
                "version": "2.1.0",
                "gitBranch": "",
                "type": role,
                "message": body,
                "uuid": uuid,
                "timestamp": iso_timestamp(message_time(created_ms, index)),
            }),
        )?;
        parent_uuid = Some(uuid);
    }
    Ok(())
}

fn write_codex_jsonl(
    file: &mut File,
    new_id: &str,
    cwd: &str,
    created_ms: i64,
    messages: &[Entry],
) -> Result<()> {
    // Codex resolves `codex resume <id>` against its `threads` SQLite index,
    // which it populates by deserializing this `session_meta` record. A partial
    // payload fails to parse and yields a degenerate (unresumable) thread row,
    // so we emit the full schema Codex expects.
    write_line(
        file,
        json!({
            "timestamp": iso_timestamp(created_ms),
            "type": "session_meta",
            "payload": {
                "id": new_id,
                "timestamp": iso_timestamp(created_ms),
                "cwd": cwd,
                "originator": "codex_cli_rs",
                "cli_version": CODEX_SESSION_CLI_VERSION,
                "source": "cli",
                "thread_source": "user",
                "model_provider": "openai",
                "git": null
            }
        }),
    )?;

    // The model reads `response_item`s; Codex's apps draw the conversation,
    // and its thread lists find it, from the turn events next to them.
    let mut turn: Option<CodexTurn> = None;
    for (index, message) in messages.iter().enumerate() {
        let at = message_time(created_ms, index);
        let role = role_name(message.role);
        if message.role == Role::User || turn.is_none() {
            if let Some(done) = turn.take() {
                done.complete(file, at)?;
            }
            let started = CodexTurn::start(at);
            write_line(file, started.started_event())?;
            turn = Some(started);
        }
        let item = |content_type: &str| {
            json!({
                "timestamp": iso_timestamp(at),
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": role,
                    "content": [{ "type": content_type, "text": message.content }]
                }
            })
        };
        let event = |payload: Value| json!({ "timestamp": iso_timestamp(at), "type": "event_msg", "payload": payload });
        match message.role {
            Role::User => {
                write_line(file, item("input_text"))?;
                write_line(
                    file,
                    event(json!({
                        "type": "user_message",
                        "message": message.content,
                        "images": [],
                        "local_images": [],
                        "audio": [],
                        "local_audio": [],
                        "text_elements": []
                    })),
                )?;
            }
            Role::Assistant => {
                write_line(
                    file,
                    event(json!({
                        "type": "agent_message",
                        "message": message.content,
                        "phase": "final_answer",
                        "memory_citation": null
                    })),
                )?;
                write_line(file, item("output_text"))?;
                if let Some(turn) = turn.as_mut() {
                    turn.last_agent_message = Some(message.content.clone());
                }
            }
        }
    }
    if let Some(done) = turn {
        done.complete(file, message_time(created_ms, messages.len()))?;
    }
    Ok(())
}

/// One user turn in a Codex rollout, bracketed by the events Codex writes.
struct CodexTurn {
    id: String,
    started_ms: i64,
    last_agent_message: Option<String>,
}

impl CodexTurn {
    fn start(started_ms: i64) -> Self {
        Self {
            id: uuid::Uuid::now_v7().to_string(),
            started_ms,
            last_agent_message: None,
        }
    }

    fn started_event(&self) -> Value {
        json!({
            "timestamp": iso_timestamp(self.started_ms),
            "type": "event_msg",
            "payload": {
                "type": "task_started",
                "turn_attribution": {
                    "turn_id": self.id,
                    "turn_trigger": "user",
                    "parent_turn_id": null,
                    "initiating_agent_path": null,
                    "root_turn_id": self.id
                },
                "turn_id": self.id,
                "root_turn_id": self.id,
                "started_at": self.started_ms / 1000,
                "collaboration_mode_kind": "default"
            }
        })
    }

    fn complete(self, file: &mut File, completed_ms: i64) -> Result<()> {
        write_line(
            file,
            json!({
                "timestamp": iso_timestamp(completed_ms),
                "type": "event_msg",
                "payload": {
                    "type": "task_complete",
                    "root_turn_id": self.id,
                    "turn_id": self.id,
                    "last_agent_message": self.last_agent_message,
                    "started_at": self.started_ms / 1000,
                    "completed_at": completed_ms / 1000,
                    "duration_ms": completed_ms - self.started_ms
                }
            }),
        )
    }
}

fn write_droid_jsonl(
    file: &mut File,
    new_id: &str,
    cwd: &str,
    created_ms: i64,
    summary: &str,
    messages: &[Entry],
) -> Result<()> {
    write_line(
        file,
        json!({
            "type": "session_start",
            "id": new_id,
            "cwd": cwd,
            "title": summary,
            "timestamp": iso_timestamp(created_ms)
        }),
    )?;

    for (index, message) in messages.iter().enumerate() {
        write_line(
            file,
            json!({
                "type": "message",
                "timestamp": iso_timestamp(message_time(created_ms, index)),
                "message": {
                    "role": role_name(message.role),
                    "content": [
                        {
                            "type": "text",
                            "text": message.content
                        }
                    ]
                }
            }),
        )?;
    }
    Ok(())
}

fn transfer_summary(meta: &ConversationMeta, messages: &[Entry]) -> String {
    meta.summary
        .as_deref()
        .map(|summary| single_line(summary, 240))
        .filter(|summary| !summary.is_empty())
        .or_else(|| {
            messages
                .iter()
                .find(|message| message.role == Role::User && !message.content.trim().is_empty())
                .map(|message| single_line(&message.content, 240))
        })
        .unwrap_or_else(|| format!("Transferred from {} {}", meta.harness.badge(), meta.id))
}

fn claude_message_body(message: &Entry, role: &str, uuid: &str) -> Value {
    if role == "assistant" {
        json!({
            "model": message
                .model
                .as_deref()
                .unwrap_or("claude-sonnet-4-5-20250929"),
            "id": format!("msg_{}", uuid.replace('-', "")),
            "type": "message",
            "role": "assistant",
            "content": [
                {
                    "type": "text",
                    "text": message.content
                }
            ],
            "stop_reason": null,
            "stop_sequence": null,
            "usage": {
                "input_tokens": 0,
                "output_tokens": 0
            }
        })
    } else {
        json!({
            "role": "user",
            "content": message.content
        })
    }
}

/// The target Harness cannot represent the source's Tool calls, so a
/// transferred Session carries each one as assistant text with its output.
#[derive(Debug, Clone)]
struct Entry {
    role: Role,
    content: String,
    model: Option<String>,
}

fn entries_from_transcript(transcript: &Transcript) -> Vec<Entry> {
    let mut entries = Vec::new();
    for turn in &transcript.turns {
        for part in &turn.parts {
            let content = match part {
                Part::Text { text, .. } | Part::Notice { text, .. } => text.clone(),
                Part::Thinking { .. } => continue,
                Part::ToolCall(call) => {
                    let mut content = format!("Tool call {}: {}", call.name, call.target);
                    if let Some(output) = &call.output {
                        content.push_str(&format!("\n\n```\n{output}\n```"));
                    }
                    content
                }
            };
            entries.push(Entry {
                role: turn.role,
                content,
                model: turn.model.clone(),
            });
        }
    }
    entries
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::User => "user",
        Role::Assistant => "assistant",
    }
}

fn write_line(file: &mut File, value: serde_json::Value) -> Result<()> {
    writeln!(file, "{}", value)?;
    Ok(())
}

fn message_time(created_ms: i64, index: usize) -> i64 {
    created_ms.saturating_add(index as i64 + 1)
}

fn iso_timestamp(ms: i64) -> String {
    timestamp(ms).to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn timestamp(ms: i64) -> chrono::DateTime<Utc> {
    Utc.timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(Utc::now)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::{CodexReader, ConversationMeta, FactoryReader, SessionKind};

    fn meta(harness: Harness, file: PathBuf) -> ConversationMeta {
        ConversationMeta {
            id: "source-session".to_string(),
            harness,
            path: Some("/work/app".to_string()),
            created_at: Some(1_700_000_000_000),
            updated_at: None,
            file,
            summary: Some("Source summary".to_string()),
            custom_title: None,
            kind: SessionKind::File,
            archived: false,
            git_branch: None,
            model: None,
        }
    }

    fn messages() -> Transcript {
        use crate::transcript::{ToolCall, TranscriptBuilder, TurnMeta};
        let mut builder = TranscriptBuilder::new();
        let text = |key: &str, text: &str| Part::Text {
            key: key.into(),
            text: text.into(),
        };
        builder.push("u", Role::User, TurnMeta::default(), text("u", "hello"));
        let assistant = TurnMeta {
            model: Some("gpt-test".into()),
            timestamp_ms: None,
        };
        builder.push("a", Role::Assistant, assistant.clone(), text("a", "hi"));
        let mut call = ToolCall::new("t", "Bash", serde_json::json!({"command": "ls"}));
        call.finish(Some("tool output".into()), false);
        builder.push("a", Role::Assistant, assistant, Part::ToolCall(call));
        builder.finish()
    }

    fn texts(transcript: &Transcript) -> Vec<(Role, String)> {
        transcript
            .turns
            .iter()
            .flat_map(|turn| {
                turn.parts.iter().filter_map(move |part| match part {
                    Part::Text { text, .. } => Some((turn.role, text.clone())),
                    _ => None,
                })
            })
            .collect()
    }

    fn roots(temp: &TempDir) -> TransferRoots {
        TransferRoots {
            claude_projects_dir: temp.path().join("claude-projects"),
            codex_sessions_dir: temp.path().join("codex-sessions"),
            droid_sessions_dir: temp.path().join("factory-sessions"),
            claude_desktop_dir: temp.path().join("claude-desktop"),
        }
    }

    #[test]
    fn copies_offer_both_claude_histories_but_not_the_one_it_is_in() {
        let temp = TempDir::new().unwrap();
        let mut source = meta(Harness::Claude, temp.path().join("source.jsonl"));
        assert_eq!(
            Destination::offered_for(&source),
            [
                Destination::ClaudeDesktop,
                Destination::Codex,
                Destination::Droid
            ]
        );
        source.kind = SessionKind::ClaudeDesktop;
        assert_eq!(
            Destination::offered_for(&source),
            [
                Destination::ClaudeTerminal,
                Destination::Codex,
                Destination::Droid
            ]
        );
        let codex = meta(Harness::Codex, temp.path().join("rollout.jsonl"));
        assert_eq!(Destination::offered_for(&codex).len(), 3);
        assert!(copy_session(
            &source,
            &messages(),
            Destination::ClaudeDesktop,
            &roots(&temp)
        )
        .is_err());
    }

    #[test]
    fn copying_into_the_desktop_app_also_records_it_in_its_code_tab() {
        let temp = TempDir::new().unwrap();
        let roots = roots(&temp);
        fs::create_dir_all(&roots.claude_desktop_dir).unwrap();
        fs::write(
            roots.claude_desktop_dir.join("config.json"),
            r#"{"lastKnownAccountUuid":"acct","lastActiveOrgUuid":"org"}"#,
        )
        .unwrap();
        let mut source = meta(Harness::Codex, temp.path().join("rollout.jsonl"));
        source.path = Some(temp.path().display().to_string());

        let done = copy_session(&source, &messages(), Destination::ClaudeDesktop, &roots).unwrap();
        assert_eq!(done.target_harness, Harness::Claude);
        assert!(done.new_path.starts_with(&roots.claude_projects_dir));
        let desktop = ClaudeDesktop::at(roots.claude_desktop_dir.clone());
        assert_eq!(
            desktop
                .code_sessions()
                .get(&done.new_id)
                .cloned()
                .flatten()
                .as_deref(),
            Some("Source summary")
        );

        let terminal =
            copy_session(&source, &messages(), Destination::ClaudeTerminal, &roots).unwrap();
        assert!(!desktop.code_sessions().contains_key(&terminal.new_id));

        let mut claude = meta(Harness::Claude, done.new_path.clone());
        claude.path = source.path.clone();
        let back = copy_session(&claude, &messages(), Destination::ClaudeDesktop, &roots).unwrap();
        assert_ne!(
            back.new_id, claude.id,
            "a terminal session copies into the app"
        );
    }

    #[test]
    fn a_desktop_copy_that_cannot_be_recorded_leaves_nothing_behind() {
        let temp = TempDir::new().unwrap();
        let roots = roots(&temp);
        let mut source = meta(Harness::Codex, temp.path().join("rollout.jsonl"));
        source.path = Some(temp.path().display().to_string());
        assert!(copy_session(&source, &messages(), Destination::ClaudeDesktop, &roots).is_err());
        let written = walkdir::WalkDir::new(&roots.claude_projects_dir)
            .into_iter()
            .flatten()
            .filter(|entry| entry.file_type().is_file())
            .count();
        assert_eq!(written, 0, "no account recorded, so no transcript either");
    }

    #[test]
    fn codex_copies_carry_turn_events_and_are_listed_in_codex() {
        use crate::codex_store::{read_thread, test_support::create_state_db};
        let temp = TempDir::new().unwrap();
        let home = CodexHome::at(temp.path().join(".codex"));
        let conn = create_state_db(&home);
        let roots = TransferRoots {
            codex_sessions_dir: home.sessions_dir(),
            ..roots(&temp)
        };
        let source = meta(Harness::Claude, temp.path().join("source.jsonl"));
        let done = copy_session(&source, &messages(), Destination::Codex, &roots).unwrap();

        let lines: Vec<Value> = fs::read_to_string(&done.new_path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let events = |kind: &str| -> Vec<String> {
            lines
                .iter()
                .filter(|line| line["type"] == "event_msg" && line["payload"]["type"] == kind)
                .map(|line| {
                    line["payload"]["message"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        };
        let said = |role: &str| -> Vec<String> {
            lines
                .iter()
                .filter(|line| line["type"] == "response_item" && line["payload"]["role"] == role)
                .map(|line| {
                    line["payload"]["content"][0]["text"]
                        .as_str()
                        .unwrap()
                        .to_string()
                })
                .collect()
        };
        assert_eq!(said("user").len(), 1);
        assert_eq!(said("assistant").len(), 2);
        assert_eq!(
            events("user_message"),
            said("user"),
            "Codex draws each user message"
        );
        assert_eq!(events("agent_message"), said("assistant"));
        assert_eq!(events("task_started").len(), 1);
        assert_eq!(events("task_complete").len(), 1);

        let thread = read_thread(&home, &done.new_id).expect("listed in Codex");
        assert_eq!(thread.rollout_path, done.new_path);
        let (preview, has_user_event): (String, i64) = conn
            .query_row(
                "SELECT preview, has_user_event FROM threads WHERE id = ?1",
                [&done.new_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            preview,
            said("user")[0],
            "Codex's lists skip threads without one"
        );
        assert_eq!(has_user_event, 1);

        let reread = texts(&CodexReader::parse_file(&done.new_path).unwrap().1);
        assert_eq!(reread.len(), 3, "each message once: {reread:?}");
    }

    #[test]
    fn transfers_claude_session_to_codex_rollout() {
        let temp = TempDir::new().expect("temp dir");
        let source_file = temp.path().join("source.jsonl");
        let source = meta(Harness::Claude, source_file);

        let result =
            transfer_session_with_roots(&source, &messages(), Harness::Codex, &roots(&temp))
                .expect("transfer");

        assert_eq!(result.source_harness, Harness::Claude);
        assert_eq!(result.target_harness, Harness::Codex);
        assert!(result.new_path.exists());
        assert!(result
            .new_path
            .strip_prefix(temp.path().join("codex-sessions"))
            .is_ok());

        // Codex resolves `resume` from a thread index it builds by parsing
        // session_meta, so the payload must carry the full schema.
        let raw = std::fs::read_to_string(&result.new_path).expect("read codex transfer");
        let session_meta: Value = serde_json::from_str(raw.lines().next().expect("session_meta"))
            .expect("valid session_meta json");
        let payload = &session_meta["payload"];
        assert_eq!(payload["id"], result.new_id);
        assert_eq!(payload["cwd"], "/work/app");
        assert_eq!(payload["source"], "cli");
        assert_eq!(payload["model_provider"], "openai");
        assert!(payload["cli_version"]
            .as_str()
            .is_some_and(|v| !v.is_empty()));
        assert!(payload.get("originator").is_some());

        let (meta, parsed) = CodexReader::parse_file(&result.new_path).expect("parse codex");
        assert_eq!(meta.harness, Harness::Codex);
        assert_eq!(meta.id, result.new_id);
        assert_eq!(meta.path.as_deref(), Some("/work/app"));
        let parsed = texts(&parsed);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0], (Role::User, "hello".to_string()));
        assert_eq!(parsed[1], (Role::Assistant, "hi".to_string()));
        assert_eq!(parsed[2].0, Role::Assistant);
        assert!(parsed[2].1.contains("tool output"));
    }

    #[test]
    fn transfers_codex_session_to_claude_jsonl() {
        let temp = TempDir::new().expect("temp dir");
        let source_file = temp.path().join("source.jsonl");
        let source = meta(Harness::Codex, source_file);

        let result =
            transfer_session_with_roots(&source, &messages(), Harness::Claude, &roots(&temp))
                .expect("transfer");

        assert!(result.new_path.exists());
        assert!(result
            .new_path
            .strip_prefix(temp.path().join("claude-projects"))
            .is_ok());

        let (meta, parsed) =
            crate::ChatReader::parse_conversation_file(&result.new_path).expect("parse claude");
        assert_eq!(meta.harness, Harness::Claude);
        assert_eq!(meta.path.as_deref(), Some("/work/app"));
        let parsed = texts(&parsed);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].0, Role::User);
        assert_eq!(parsed[1].0, Role::Assistant);
        assert!(parsed[2].1.contains("Tool call Bash: ls"));

        let raw = std::fs::read_to_string(&result.new_path).expect("read claude transfer");
        let records: Vec<Value> = raw
            .lines()
            .map(|line| serde_json::from_str(line).expect("valid jsonl record"))
            .collect();
        assert_eq!(records.len(), 3);
        assert_eq!(records[0]["type"], "user");
        assert_eq!(records[0]["sessionId"], result.new_id);
        assert_eq!(records[0]["cwd"], "/work/app");
        assert!(records[0]["uuid"]
            .as_str()
            .is_some_and(|uuid| !uuid.is_empty()));
        assert!(records[0]["parentUuid"].is_null());
        assert_eq!(records[1]["type"], "assistant");
        assert_eq!(records[1]["parentUuid"], records[0]["uuid"]);
        assert_eq!(records[1]["message"]["role"], "assistant");
    }

    #[test]
    fn transfers_claude_session_to_droid_jsonl() {
        let temp = TempDir::new().expect("temp dir");
        let source_file = temp.path().join("source.jsonl");
        let source = meta(Harness::Claude, source_file);

        let result =
            transfer_session_with_roots(&source, &messages(), Harness::Droid, &roots(&temp))
                .expect("transfer");

        assert!(result.new_path.exists());
        assert!(result
            .new_path
            .strip_prefix(temp.path().join("factory-sessions"))
            .is_ok());

        let (meta, parsed) =
            FactoryReader::parse_session_file(&result.new_path).expect("parse droid");
        assert_eq!(meta.harness, Harness::Droid);
        assert_eq!(meta.path.as_deref(), Some("/work/app"));
        assert_eq!(meta.summary.as_deref(), Some("Source summary"));
        let roles: Vec<Role> = texts(&parsed).into_iter().map(|(role, _)| role).collect();
        assert_eq!(roles, vec![Role::User, Role::Assistant, Role::Assistant]);
    }

    #[test]
    fn rejects_same_harness_transfer() {
        let temp = TempDir::new().expect("temp dir");
        let source = meta(Harness::Claude, temp.path().join("source.jsonl"));

        let error =
            transfer_session_with_roots(&source, &messages(), Harness::Claude, &roots(&temp))
                .expect_err("same-harness transfer should fail");

        assert!(error.to_string().contains("already a Claude Code session"));
    }

    #[test]
    fn rejects_opencode_transfer_target() {
        let temp = TempDir::new().expect("temp dir");
        let source = meta(Harness::Claude, temp.path().join("source.jsonl"));

        let error =
            transfer_session_with_roots(&source, &messages(), Harness::Opencode, &roots(&temp))
                .expect_err("opencode target should fail");

        assert!(error.to_string().contains("OpenCode"));
    }
}
