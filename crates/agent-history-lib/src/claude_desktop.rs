//! What the Claude desktop app keeps about the Claude Code sessions it runs.
//!
//! The app records each session in `<app dir>/<folder>/<account>/<org>/local_<id>.json`:
//!
//! - Code-tab sessions (`claude-code-sessions`) run Claude Code on this
//!   machine, so their transcripts are ordinary `~/.claude/projects` files;
//!   the record adds the title the app shows.
//! - Cowork sessions (`local-agent-mode-sessions`) run Claude Code inside the
//!   app's virtual machine. Their transcripts stay in the app's folder, in
//!   `local_<id>/.claude/projects/<encoded cwd>/<cli session id>.jsonl`, and
//!   their working directory only exists in the VM, so the record's
//!   user-selected folder stands in for it.
//!
//! The only thing written is a new Code-tab record, so that a session copied
//! into Claude Code shows up in the app as well as in the terminal.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::{HistoryError, Result};
use crate::reader::{ChatReader, ConversationMeta};
use crate::session::SessionKind;
use crate::writer::generate_uuid;

const CODE_SESSIONS: &str = "claude-code-sessions";
const APP_CONFIG: &str = "config.json";
const COWORK_SESSIONS: &str = "local-agent-mode-sessions";
const RECORD_PREFIX: &str = "local_";

/// The app's record of one session.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Record {
    cli_session_id: Option<String>,
    title: Option<String>,
    is_archived: bool,
    created_at: Option<i64>,
    last_activity_at: Option<i64>,
    user_selected_folders: Vec<String>,
    model: Option<String>,
}

impl Record {
    fn title(&self) -> Option<String> {
        self.title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_string)
    }
}

/// The Claude desktop app's folder (`~/Library/Application Support/Claude`
/// on macOS).
#[derive(Debug, Clone)]
pub struct ClaudeDesktop {
    root: PathBuf,
}

impl ClaudeDesktop {
    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder holding Cowork sessions, for watching.
    pub fn cowork_dir(&self) -> PathBuf {
        self.root.join(COWORK_SESSIONS)
    }

    /// The folder holding Code-tab session records, for watching.
    pub fn code_dir(&self) -> PathBuf {
        self.root.join(CODE_SESSIONS)
    }

    /// The app's Code-tab sessions by Claude Code session id, with the
    /// title it shows for each.
    pub fn code_sessions(&self) -> HashMap<String, Option<String>> {
        records(&self.code_dir())
            .into_iter()
            .filter_map(|(_, record)| Some((record.cli_session_id.clone()?, record.title())))
            .collect()
    }

    /// Marks a Claude Code session the app's Code tab runs, and gives it the
    /// app's title when Claude Code has none.
    pub fn apply_code_session(meta: &mut ConversationMeta, title: Option<String>) {
        meta.kind = SessionKind::ClaudeDesktop;
        if meta.custom_title.is_none() {
            meta.custom_title = title;
        }
    }

    /// Records the Claude Code session in `session` in the app's Code tab,
    /// under the account and organisation the app last used, and returns the
    /// record's file.
    pub fn add_code_session(&self, session: &NewCodeSession) -> Result<PathBuf> {
        let folder = self.active_code_dir()?;
        if !Path::new(session.cwd).is_dir() {
            return Err(HistoryError::Unsupported(format!(
                "the Claude desktop app needs the session's folder, and {} isn't there",
                session.cwd
            )));
        }
        let id = format!("{RECORD_PREFIX}{}", generate_uuid());
        let mut record = serde_json::json!({
            "recordKind": "ccd",
            "sessionId": id,
            "cliSessionId": session.cli_session_id,
            "cwd": session.cwd,
            "originCwd": session.cwd,
            "createdAt": session.created_ms,
            "lastActivityAt": session.updated_ms,
            "lastFocusedAt": session.updated_ms,
            "isArchived": false,
            "isStarred": false,
            "title": session.title,
            "titleSource": "user",
            "permissionMode": "default",
            "enabledMcpTools": {},
            "remoteMcpServersConfig": [],
            "alwaysAllowedReasons": [],
            "sessionPermissionUpdates": [],
            "spawnSeed": {},
        });
        if let Some(model) = session.model.filter(|model| model.starts_with("claude")) {
            record["model"] = model.into();
        }
        fs::create_dir_all(&folder)?;
        let file = folder.join(format!("{id}.json"));
        let staging = folder.join(format!(".{id}.json.tmp"));
        fs::write(&staging, serde_json::to_vec_pretty(&record)?)?;
        fs::rename(&staging, &file)?;
        Ok(file)
    }

    /// `claude-code-sessions/<account>/<organisation>` for the account and
    /// organisation the app's settings say it last used.
    fn active_code_dir(&self) -> Result<PathBuf> {
        let config: serde_json::Value = fs::read(self.root.join(APP_CONFIG))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let setting = |key: &str| {
            config
                .get(key)
                .and_then(|value| value.as_str())
                .filter(|value| !value.is_empty() && !value.contains(['/', '\\', '.']))
                .map(str::to_string)
        };
        match (
            setting("lastKnownAccountUuid"),
            setting("lastActiveOrgUuid"),
        ) {
            (Some(account), Some(org)) => Ok(self.code_dir().join(account).join(org)),
            _ => Err(HistoryError::Unsupported(
                "open the Claude desktop app and sign in first: it hasn't recorded an account yet"
                    .into(),
            )),
        }
    }

    /// Cowork sessions that are (`archived`) or are not archived in the app.
    pub fn cowork_sessions(&self, archived: bool) -> Vec<ConversationMeta> {
        records(&self.cowork_dir())
            .into_iter()
            .filter(|(_, record)| record.is_archived == archived)
            .filter_map(|(file, record)| cowork_session(&file, &record))
            .collect()
    }

    /// Gives `meta`, freshly read from its transcript, what the app knows
    /// about it: a Cowork session's title, folder, dates and kind, or a
    /// Code-tab session's title when Claude Code has none.
    pub fn annotate(&self, meta: &mut ConversationMeta) {
        if meta.file.starts_with(self.cowork_dir()) {
            if let Some((_, record)) = cowork_record_of(&meta.file) {
                apply_cowork(meta, &record);
            }
        } else if let Some(title) = self.code_sessions().remove(&meta.id) {
            Self::apply_code_session(meta, title);
        }
    }
}

/// A Claude Code session to show in the app's Code tab.
#[derive(Debug, Clone)]
pub struct NewCodeSession<'a> {
    pub cli_session_id: &'a str,
    pub cwd: &'a str,
    pub title: &'a str,
    pub model: Option<&'a str>,
    pub created_ms: i64,
    pub updated_ms: i64,
}

/// Every `local_*.json` record two folders below `dir` (account, then
/// organisation).
fn records(dir: &Path) -> Vec<(PathBuf, Record)> {
    let mut out = Vec::new();
    for account in subdirectories(dir) {
        for org in subdirectories(&account) {
            let Ok(entries) = fs::read_dir(&org) else {
                continue;
            };
            for entry in entries.flatten() {
                let file = entry.path();
                if is_record(&file) {
                    if let Some(record) = read_record(&file) {
                        out.push((file, record));
                    }
                }
            }
        }
    }
    out
}

fn subdirectories(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect()
}

fn is_record(file: &Path) -> bool {
    file.extension().is_some_and(|ext| ext == "json")
        && file
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(RECORD_PREFIX))
}

fn read_record(file: &Path) -> Option<Record> {
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}

/// The transcript a Cowork record points at, if the VM wrote one.
fn cowork_transcript(record_file: &Path, record: &Record) -> Option<PathBuf> {
    let name = format!("{}.jsonl", record.cli_session_id.as_deref()?);
    let projects = record_file
        .with_extension("")
        .join(".claude")
        .join("projects");
    subdirectories(&projects)
        .into_iter()
        .map(|project| project.join(&name))
        .find(|transcript| transcript.is_file())
}

/// The record of the Cowork session whose folder holds `transcript`.
fn cowork_record_of(transcript: &Path) -> Option<(PathBuf, Record)> {
    transcript.ancestors().find_map(|folder| {
        let name = folder.file_name()?.to_str()?;
        if !name.starts_with(RECORD_PREFIX) {
            return None;
        }
        let record_file = folder.with_extension("json");
        Some((record_file.clone(), read_record(&record_file)?))
    })
}

fn cowork_session(record_file: &Path, record: &Record) -> Option<ConversationMeta> {
    let transcript = cowork_transcript(record_file, record)?;
    let projects = transcript.parent()?.parent()?.to_path_buf();
    let mut meta = ChatReader::with_projects_dir(projects)
        .list_conversations()
        .ok()?
        .into_iter()
        .find(|meta| meta.file == transcript)?;
    apply_cowork(&mut meta, record);
    Some(meta)
}

fn apply_cowork(meta: &mut ConversationMeta, record: &Record) {
    meta.kind = SessionKind::Cowork;
    meta.path = record.user_selected_folders.first().cloned();
    meta.custom_title = record.title().or(meta.custom_title.take());
    meta.created_at = record.created_at.or(meta.created_at);
    meta.updated_at = record.last_activity_at.or(meta.updated_at);
    meta.model = meta.model.take().or_else(|| record.model.clone());
    meta.git_branch = None;
    meta.archived = record.is_archived;
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::harness::Harness;

    const ACCOUNT_ORG: [&str; 2] = ["account", "org"];

    fn write_record(root: &Path, folder: &str, id: &str, record: serde_json::Value) -> PathBuf {
        let dir = root.join(folder).join(ACCOUNT_ORG[0]).join(ACCOUNT_ORG[1]);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("{RECORD_PREFIX}{id}.json"));
        fs::write(&file, record.to_string()).unwrap();
        file
    }

    /// A Cowork session in `root` with a two-message transcript.
    pub(crate) fn write_cowork(root: &Path, id: &str, cli_id: &str, archived: bool) -> PathBuf {
        let record = write_record(
            root,
            COWORK_SESSIONS,
            id,
            serde_json::json!({
                "sessionId": format!("{RECORD_PREFIX}{id}"),
                "cliSessionId": cli_id,
                "cwd": "/sessions/brave-quiet-turing",
                "userSelectedFolders": ["/Users/me/Documents/taxes"],
                "createdAt": 1_790_000_000_000_i64,
                "lastActivityAt": 1_790_000_600_000_i64,
                "isArchived": archived,
                "title": "Sort the receipts",
                "model": "claude-opus-4-6",
            }),
        );
        let project = record
            .with_extension("")
            .join(".claude/projects/-sessions-brave-quiet-turing");
        fs::create_dir_all(&project).unwrap();
        let transcript = project.join(format!("{cli_id}.jsonl"));
        let lines = [
            serde_json::json!({"type":"user","sessionId":cli_id,"cwd":"/sessions/brave-quiet-turing","timestamp":"2026-09-21T10:00:00Z","uuid":"u1","message":{"role":"user","content":"Sort the receipts by month"}}),
            serde_json::json!({"type":"assistant","sessionId":cli_id,"cwd":"/sessions/brave-quiet-turing","timestamp":"2026-09-21T10:01:00Z","uuid":"a1","parentUuid":"u1","message":{"role":"assistant","model":"claude-opus-4-6","content":[{"type":"text","text":"Sorted 42 receipts into 12 folders."}]}}),
        ];
        let body: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
        fs::write(&transcript, body.join("\n") + "\n").unwrap();
        transcript
    }

    #[test]
    fn cowork_sessions_list_with_the_apps_title_folder_and_dates() {
        let home = tempfile::tempdir().unwrap();
        let desktop = ClaudeDesktop::at(home.path().to_path_buf());
        let transcript = write_cowork(home.path(), "one", "cli-one", false);
        write_cowork(home.path(), "two", "cli-two", true);
        write_record(
            home.path(),
            COWORK_SESSIONS,
            "never-ran",
            serde_json::json!({"cliSessionId": "cli-missing", "title": "Empty"}),
        );

        let live = desktop.cowork_sessions(false);
        assert_eq!(live.len(), 1, "archived and transcript-less ones stay out");
        let meta = &live[0];
        assert_eq!(meta.id, "cli-one");
        assert_eq!(meta.harness, Harness::Claude);
        assert_eq!(meta.kind, SessionKind::Cowork);
        assert_eq!(meta.file, transcript);
        assert_eq!(meta.title(), Some("Sort the receipts"));
        assert_eq!(meta.path.as_deref(), Some("/Users/me/Documents/taxes"));
        assert_eq!(meta.created_at, Some(1_790_000_000_000));
        assert_eq!(meta.updated_at, Some(1_790_000_600_000));
        assert!(!meta.archived);

        let archived = desktop.cowork_sessions(true);
        assert_eq!(archived.len(), 1);
        assert!(archived[0].archived);
    }

    #[test]
    fn annotating_a_reread_transcript_restores_what_the_app_knows() {
        let home = tempfile::tempdir().unwrap();
        let desktop = ClaudeDesktop::at(home.path().to_path_buf());
        let transcript = write_cowork(home.path(), "one", "cli-one", false);
        let (mut meta, _) = ChatReader::parse_conversation_file(&transcript).unwrap();
        assert_eq!(meta.path.as_deref(), Some("/sessions/brave-quiet-turing"));

        desktop.annotate(&mut meta);
        assert_eq!(meta.kind, SessionKind::Cowork);
        assert_eq!(meta.path.as_deref(), Some("/Users/me/Documents/taxes"));
        assert_eq!(meta.title(), Some("Sort the receipts"));
    }

    #[test]
    fn code_tab_sessions_get_the_apps_title_unless_renamed() {
        let home = tempfile::tempdir().unwrap();
        let desktop = ClaudeDesktop::at(home.path().to_path_buf());
        write_record(
            home.path(),
            CODE_SESSIONS,
            "code",
            serde_json::json!({"cliSessionId": "cli-code", "title": "Security review", "cwd": "/repo"}),
        );
        assert_eq!(
            desktop
                .code_sessions()
                .get("cli-code")
                .cloned()
                .flatten()
                .as_deref(),
            Some("Security review")
        );

        let mut meta = ConversationMeta {
            id: "cli-code".into(),
            harness: Harness::Claude,
            path: Some("/repo".into()),
            created_at: None,
            updated_at: None,
            file: home.path().join("elsewhere/cli-code.jsonl"),
            summary: Some("first prompt".into()),
            custom_title: None,
            git_branch: None,
            model: None,
            kind: SessionKind::File,
            archived: false,
        };
        desktop.annotate(&mut meta);
        assert_eq!(meta.title(), Some("Security review"));
        assert_eq!(meta.kind, SessionKind::ClaudeDesktop);

        meta.custom_title = Some("My name".into());
        desktop.annotate(&mut meta);
        assert_eq!(meta.title(), Some("My name"));
    }

    #[test]
    fn added_code_sessions_land_in_the_apps_active_organisation() {
        let home = tempfile::tempdir().unwrap();
        let desktop = ClaudeDesktop::at(home.path().to_path_buf());
        let session = NewCodeSession {
            cli_session_id: "cli-new",
            cwd: home.path().to_str().unwrap(),
            title: "Port the parser",
            model: Some("gpt-5.5-codex"),
            created_ms: 1_790_000_000_000,
            updated_ms: 1_790_000_600_000,
        };
        assert!(
            desktop.add_code_session(&session).is_err(),
            "no account recorded yet"
        );

        fs::write(
            home.path().join(APP_CONFIG),
            r#"{"lastKnownAccountUuid":"acct","lastActiveOrgUuid":"org-2"}"#,
        )
        .unwrap();
        let file = desktop.add_code_session(&session).unwrap();
        assert_eq!(
            file.parent().unwrap(),
            home.path().join(CODE_SESSIONS).join("acct/org-2")
        );
        let record: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(record["cliSessionId"], "cli-new");
        assert_eq!(record["cwd"], session.cwd);
        assert_eq!(record["title"], "Port the parser");
        assert_eq!(record["isArchived"], false);
        assert!(record.get("model").is_none(), "not a Claude model");
        assert_eq!(
            desktop
                .code_sessions()
                .get("cli-new")
                .cloned()
                .flatten()
                .as_deref(),
            Some("Port the parser"),
            "the app's own listing sees it"
        );

        let gone = NewCodeSession {
            cwd: "/no/such/folder",
            ..session
        };
        assert!(desktop.add_code_session(&gone).is_err(), "needs the folder");
    }
}
