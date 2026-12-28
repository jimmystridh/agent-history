//! Reader for Google Antigravity history (`~/.gemini`): the Antigravity IDE
//! and the `agy` CLI.
//!
//! Every conversation is its own SQLite file of protobuf-encoded steps under
//! `<app>/conversations/<id>.db`. The CLI also keeps
//! `antigravity-cli/conversation_summaries.db`, which titles the
//! conversations of both apps; conversations it does not know are described
//! from their own `trajectory_metadata_blob`.

use prost::Message;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::antigravity_annotations::Annotations;
use crate::antigravity_pb::{
    step_status, step_type, Step, StepMetadata, TrajectoryMetadata, TrajectorySummary, Workspace,
};
use crate::error::{HistoryError, Result};
use crate::formatting::single_line;
use crate::harness::Harness;
use crate::reader::ConversationMeta;
use crate::session::SessionKind;
use crate::transcript::{
    ChildRef, Part, Role, TokenUsage, ToolCall, ToolKind, Transcript, TranscriptBuilder, TurnMeta,
};

/// The Antigravity apps that keep conversations below `~/.gemini`.
const APP_DIRS: [&str; 3] = ["antigravity-cli", "antigravity", "antigravity-ide"];

/// A conversation written to this recently may still be running.
const RUNNING_WINDOW: Duration = Duration::from_secs(30);

pub struct AntigravityReader {
    home: PathBuf,
}

/// What `conversation_summaries.db` knows about one conversation.
#[derive(Clone)]
struct Summary {
    title: String,
    preview: String,
    created_ms: Option<i64>,
    updated_ms: Option<i64>,
    workspace: Option<Workspace>,
    parent: String,
}

impl AntigravityReader {
    /// `home` is the `~/.gemini` directory.
    pub fn with_home(home: PathBuf) -> Self {
        Self { home }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn summaries_db(&self) -> PathBuf {
        self.home
            .join("antigravity-cli")
            .join("conversation_summaries.db")
    }

    /// Every directory a conversation file can live in, for watchers.
    pub fn conversation_dirs(&self) -> Vec<PathBuf> {
        APP_DIRS
            .iter()
            .map(|app| self.home.join(app).join("conversations"))
            .collect()
    }

    /// Where each app keeps the user's annotations, for watchers.
    pub fn annotation_dirs(&self) -> Vec<PathBuf> {
        APP_DIRS
            .iter()
            .map(|app| self.home.join(app).join("annotations"))
            .collect()
    }

    fn conversation_files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = self
            .conversation_dirs()
            .iter()
            .filter_map(|dir| fs::read_dir(dir).ok())
            .flatten()
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.extension().is_some_and(|ext| ext == "db"))
            .collect();
        files.sort();
        files
    }

    pub fn file_for(&self, id: &str) -> Option<PathBuf> {
        self.conversation_dirs()
            .into_iter()
            .map(|dir| dir.join(format!("{id}.db")))
            .find(|file| file.exists())
    }

    /// Live top-level conversations; sub-agent conversations are Child
    /// Sessions.
    pub fn list_sessions(&self) -> Result<Vec<ConversationMeta>> {
        Ok(self.top_level(false))
    }

    /// Top-level conversations the user archived in Antigravity or here.
    pub fn list_archived(&self) -> Result<Vec<ConversationMeta>> {
        Ok(self.top_level(true))
    }

    fn top_level(&self, archived: bool) -> Vec<ConversationMeta> {
        self.described()
            .into_iter()
            .filter(|(_, _, summary)| summary.parent.is_empty())
            .map(|(id, file, summary)| annotated(meta_from_summary(id, file, &summary)))
            .filter(|meta| meta.archived == archived)
            .collect()
    }

    /// Every conversation file with what is known about it.
    fn described(&self) -> Vec<(String, PathBuf, Summary)> {
        let summaries = self.summaries();
        self.conversation_files()
            .into_iter()
            .filter_map(|file| {
                let id = file.file_stem()?.to_str()?.to_string();
                let summary = match summaries.get(&id) {
                    Some(known) if known.is_complete() => known.clone(),
                    Some(known) => known.clone().or(summary_from_file(&file)),
                    None => summary_from_file(&file)?,
                };
                Some((id, file, summary))
            })
            .collect()
    }

    /// The conversation and every sub-agent conversation below it, the
    /// conversation first.
    pub fn family(&self, id: &str) -> Result<Vec<(String, PathBuf)>> {
        let file = self
            .file_for(id)
            .ok_or_else(|| HistoryError::SessionNotFound(PathBuf::from(id)))?;
        let mut children: HashMap<String, Vec<(String, PathBuf)>> = HashMap::new();
        for (child, file, summary) in self.described() {
            if !summary.parent.is_empty() {
                children
                    .entry(summary.parent)
                    .or_default()
                    .push((child, file));
            }
        }
        let mut family = vec![(id.to_string(), file)];
        let mut next = 0;
        while let Some((member, _)) = family.get(next).cloned() {
            for child in children.remove(&member).unwrap_or_default() {
                family.push(child);
            }
            next += 1;
        }
        Ok(family)
    }

    /// Whether Antigravity may still be working on the conversation: it says
    /// so, or wrote to it moments ago.
    pub fn is_running(&self, id: &str, file: &Path) -> bool {
        let written_recently = content_stamp(file)
            .1
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age < RUNNING_WINDOW);
        written_recently || self.not_fully_idle(id)
    }

    pub(crate) fn running_ids(&self) -> std::collections::HashSet<String> {
        let mut ids = std::collections::HashSet::new();
        if let Ok(db) = connect(&self.summaries_db()) {
            let sql = "SELECT conversation_id FROM conversation_summaries
                       WHERE not_fully_idle IN (1, '1', 'true') OR CAST(not_fully_idle AS REAL) != 0";
            if let Ok(mut query) = db.prepare(sql) {
                if let Ok(rows) = query.query_map([], |row| row.get::<_, String>(0)) {
                    ids.extend(rows.flatten());
                }
            }
        }
        for file in self.conversation_files() {
            if content_stamp(&file)
                .1
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|age| age < RUNNING_WINDOW)
            {
                if let Some(id) = file.file_stem().and_then(|s| s.to_str()) {
                    ids.insert(id.to_string());
                }
            }
        }
        ids
    }

    fn not_fully_idle(&self, id: &str) -> bool {
        let db = self.summaries_db();
        db.exists()
            && connect(&db)
                .and_then(|conn| {
                    Ok(conn
                        .query_row(
                            "SELECT not_fully_idle FROM conversation_summaries
                             WHERE conversation_id = ?1",
                            [id],
                            |row| row.get::<_, rusqlite::types::Value>(0),
                        )
                        .optional()?)
                })
                .ok()
                .flatten()
                .is_some_and(|value| match value {
                    rusqlite::types::Value::Integer(flag) => flag != 0,
                    rusqlite::types::Value::Real(flag) => flag != 0.0,
                    rusqlite::types::Value::Text(flag) => matches!(flag.as_str(), "true" | "1"),
                    _ => false,
                })
    }

    fn summaries(&self) -> HashMap<String, Summary> {
        read_summaries(&self.summaries_db()).unwrap_or_default()
    }

    /// Parse one conversation file into its metadata and Transcript.
    pub fn parse_file(&self, file: &Path) -> Result<(ConversationMeta, Transcript)> {
        let id = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| HistoryError::SessionNotFound(file.to_path_buf()))?
            .to_string();
        let conn = connect(file)?;
        let transcript = read_transcript(&conn, file)?;
        let own = summary_from_conn(&conn, file);
        let summary = match self.summaries().remove(&id) {
            Some(known) => known.or(own),
            None => own.unwrap_or_else(|| Summary::empty(modified_ms(file))),
        };
        let mut meta = annotated(meta_from_summary(id, file.to_path_buf(), &summary));
        if meta.summary.is_none() {
            meta.summary = transcript
                .first_user_text()
                .map(|text| single_line(text, 240));
        }
        Ok((meta, transcript))
    }
}

impl Summary {
    /// The IDE's rows carry neither a created time nor a workspace.
    fn is_complete(&self) -> bool {
        self.created_ms.is_some() && self.workspace.is_some()
    }

    fn or(self, fallback: Option<Summary>) -> Self {
        let Some(fallback) = fallback else {
            return self;
        };
        Self {
            created_ms: self.created_ms.or(fallback.created_ms),
            updated_ms: self.updated_ms.or(fallback.updated_ms),
            workspace: self.workspace.or(fallback.workspace),
            parent: if self.parent.is_empty() {
                fallback.parent
            } else {
                self.parent
            },
            ..self
        }
    }

    fn empty(updated_ms: Option<i64>) -> Self {
        Self {
            title: String::new(),
            preview: String::new(),
            created_ms: updated_ms,
            updated_ms,
            workspace: None,
            parent: String::new(),
        }
    }
}

fn connect(file: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        file,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_secs(2))?;
    Ok(conn)
}

fn read_summaries(db: &Path) -> Result<HashMap<String, Summary>> {
    if !db.exists() {
        return Ok(HashMap::new());
    }
    let conn = connect(db)?;
    let mut stmt = conn.prepare(
        "SELECT conversation_id, title, preview, parent_conversation_id, raw_summary,
                last_modified_time
         FROM conversation_summaries",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<Vec<u8>>>(4)?,
            row.get::<_, Option<String>>(5)?,
        ))
    })?;
    Ok(rows
        .filter_map(std::result::Result::ok)
        .map(|(id, title, preview, parent, raw, modified)| {
            let raw = raw
                .and_then(|bytes| TrajectorySummary::decode(bytes.as_slice()).ok())
                .unwrap_or_default();
            let summary = Summary {
                // The IDE titles its rows through `preview` alone.
                title: [title, raw.summary, preview.clone()]
                    .into_iter()
                    .find(|text| !text.trim().is_empty())
                    .unwrap_or_default(),
                preview,
                created_ms: raw.created_time.and_then(|t| t.as_ms()),
                updated_ms: raw
                    .last_modified_time
                    .and_then(|t| t.as_ms())
                    .or_else(|| modified.as_deref().and_then(parse_sqlite_time)),
                workspace: raw.workspaces.into_iter().next(),
                parent,
            };
            (id, summary)
        })
        .collect())
}

fn parse_sqlite_time(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S%.f%:z")
        .ok()
        .map(|time| time.timestamp_millis())
        .filter(|ms| *ms > 0)
}

fn summary_from_file(file: &Path) -> Option<Summary> {
    summary_from_conn(&connect(file).ok()?, file)
}

/// Describes a conversation the summaries database does not know from its
/// own metadata blob and first prompt.
fn summary_from_conn(conn: &Connection, file: &Path) -> Option<Summary> {
    let blob: Vec<u8> = conn
        .query_row(
            "SELECT data FROM trajectory_metadata_blob LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten()?;
    let metadata = TrajectoryMetadata::decode(blob.as_slice()).ok()?;
    let first_prompt = conn
        .query_row(
            "SELECT step_payload FROM steps WHERE step_type = ?1 ORDER BY idx LIMIT 1",
            [step_type::USER_INPUT],
            |row| row.get::<_, Vec<u8>>(0),
        )
        .optional()
        .ok()
        .flatten()
        .and_then(|payload| Step::decode(payload.as_slice()).ok())
        .map(|step| user_text(&step))
        .unwrap_or_default();
    if first_prompt.is_empty() && metadata.parent_conversation_id.is_empty() {
        return None;
    }
    Some(Summary {
        title: String::new(),
        preview: first_prompt,
        created_ms: metadata.created_at.and_then(|t| t.as_ms()),
        updated_ms: modified_ms(file),
        workspace: metadata.workspaces.into_iter().next(),
        parent: metadata.parent_conversation_id,
    })
}

fn meta_from_summary(id: String, file: PathBuf, summary: &Summary) -> ConversationMeta {
    let workspace = summary.workspace.as_ref();
    let nonempty = |text: &str| (!text.trim().is_empty()).then(|| single_line(text, 240));
    ConversationMeta {
        id,
        harness: Harness::Antigravity,
        path: workspace.and_then(|w| path_from_uri(&w.folder_uri)),
        created_at: summary.created_ms.or(summary.updated_ms),
        updated_at: summary.updated_ms,
        file,
        summary: nonempty(&summary.preview).or_else(|| nonempty(&summary.title)),
        custom_title: nonempty(&summary.title),
        git_branch: workspace
            .map(|w| w.branch_name.clone())
            .filter(|branch| !branch.is_empty()),
        model: None,
        kind: SessionKind::File,
        archived: false,
    }
}

/// Where Antigravity keeps the user's annotations of the conversation in
/// `file`: beside its app's `conversations` directory.
pub fn annotation_file(file: &Path, id: &str) -> Option<PathBuf> {
    Some(
        file.parent()?
            .parent()?
            .join("annotations")
            .join(format!("{id}.pbtxt")),
    )
}

/// The user's own title and archived flag override what Antigravity derived.
fn annotated(mut meta: ConversationMeta) -> ConversationMeta {
    let Some(annotations) = annotation_file(&meta.file, &meta.id)
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| Annotations::parse(&text).ok())
    else {
        return meta;
    };
    meta.archived = annotations.is_archived();
    if let Some(title) = annotations.title() {
        meta.custom_title = Some(single_line(title, 240));
    }
    meta
}

/// Both files SQLite may have written, so a change shows before checkpoint.
pub fn content_stamp(file: &Path) -> (u64, Option<SystemTime>) {
    let mut wal = file.as_os_str().to_owned();
    wal.push("-wal");
    [file.to_path_buf(), PathBuf::from(wal)]
        .iter()
        .filter_map(|path| fs::metadata(path).ok())
        .fold((0, None), |(len, modified), metadata| {
            (len + metadata.len(), modified.max(metadata.modified().ok()))
        })
}

fn modified_ms(file: &Path) -> Option<i64> {
    let modified = content_stamp(file).1?;
    Some(modified.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64)
}

fn path_from_uri(uri: &str) -> Option<String> {
    let path = uri.strip_prefix("file://").unwrap_or(uri);
    (!path.is_empty()).then(|| percent_decode(path))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let hex = bytes
            .get(index + 1..index + 3)
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match (bytes[index], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                index += 3;
            }
            (byte, _) => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn read_transcript(conn: &Connection, file: &Path) -> Result<Transcript> {
    let mut stmt = conn.prepare("SELECT idx, step_type, step_payload FROM steps ORDER BY idx")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i32>(1)?,
            row.get::<_, Option<Vec<u8>>>(2)?,
        ))
    })?;
    let conversations = file.parent().unwrap_or(Path::new(""));
    let mut builder = TranscriptBuilder::new();
    for (index, kind, payload) in rows.filter_map(std::result::Result::ok) {
        if step_type::HIDDEN.contains(&kind) {
            continue;
        }
        let Some(step) = payload.and_then(|bytes| Step::decode(bytes.as_slice()).ok()) else {
            continue;
        };
        push_step(&mut builder, index, &step, conversations);
    }
    Ok(builder.finish())
}

fn push_step(builder: &mut TranscriptBuilder, index: i64, step: &Step, conversations: &Path) {
    let metadata = step.metadata.clone().unwrap_or_default();
    let meta = TurnMeta {
        model: None,
        timestamp_ms: metadata.created_at.as_ref().and_then(|t| t.as_ms()),
    };
    let key = index.to_string();
    if let Some(usage) = &metadata.model_usage {
        builder.add_usage(TokenUsage {
            input: usage.input_tokens + usage.cache_write_tokens,
            output: usage.output_tokens,
            cached: usage.cache_read_tokens,
        });
    }
    match step.r#type {
        step_type::USER_INPUT => {
            let text = user_text(step);
            if !text.trim().is_empty() {
                builder.push(
                    &key,
                    Role::User,
                    meta,
                    Part::Text {
                        key: key.clone(),
                        text,
                    },
                );
            }
        }
        step_type::PLANNER_RESPONSE => {
            let Some(response) = &step.planner_response else {
                return;
            };
            if !response.thinking.trim().is_empty() {
                let part = Part::Thinking {
                    key: format!("{key}:thinking"),
                    text: response.thinking.clone(),
                };
                builder.push(&key, Role::Assistant, meta.clone(), part);
            }
            let text = if response.modified_response.is_empty() {
                &response.response
            } else {
                &response.modified_response
            };
            if !text.trim().is_empty() {
                let part = Part::Text {
                    key: format!("{key}:text"),
                    text: text.clone(),
                };
                builder.push(&key, Role::Assistant, meta, part);
            }
        }
        step_type::SYSTEM_MESSAGE => {
            if let Some(text) = step
                .system_message
                .as_ref()
                .map(|message| system_message_text(&message.message))
                .filter(|text| !text.is_empty())
            {
                builder.push(
                    &key,
                    Role::Assistant,
                    meta,
                    Part::Notice {
                        key: key.clone(),
                        text,
                    },
                );
            }
        }
        step_type::ERROR_MESSAGE => {
            if let Some(text) = step
                .error_message
                .as_ref()
                .and_then(|message| message.error.as_ref())
                .map(error_text)
                .filter(|text| !text.is_empty())
            {
                builder.push(
                    &key,
                    Role::Assistant,
                    meta,
                    Part::Notice {
                        key: key.clone(),
                        text,
                    },
                );
            }
        }
        _ => {
            if let Some(call) = tool_call(&key, step, &metadata, conversations) {
                builder.push(&key, Role::Assistant, meta, Part::ToolCall(call));
            }
        }
    }
}

fn user_text(step: &Step) -> String {
    let Some(input) = &step.user_input else {
        return String::new();
    };
    let items: Vec<&str> = input
        .items
        .iter()
        .map(|item| item.text.as_str())
        .filter(|text| !text.is_empty())
        .collect();
    if !input.user_response.trim().is_empty() {
        input.user_response.clone()
    } else if !items.is_empty() {
        items.concat()
    } else {
        input.query.clone()
    }
}

/// Messages between agents arrive as `[Message] timestamp=… content=…`.
fn system_message_text(message: &str) -> String {
    message
        .split_once(" content=")
        .filter(|(head, _)| head.starts_with("[Message]"))
        .map(|(_, content)| format!("Message from another agent: {}", content.trim()))
        .unwrap_or_else(|| message.trim().to_string())
}

fn error_text(error: &crate::antigravity_pb::ErrorDetails) -> String {
    if error.user_error_message.is_empty() {
        error.short_error.trim().to_string()
    } else {
        error.user_error_message.trim().to_string()
    }
}

fn tool_call(
    key: &str,
    step: &Step,
    metadata: &StepMetadata,
    conversations: &Path,
) -> Option<ToolCall> {
    let call = metadata
        .tool_call
        .as_ref()
        .filter(|call| !call.name.is_empty())?;
    let args: Map<String, Value> = serde_json::from_str(&call.arguments_json).unwrap_or_default();
    let (canonical, input) = normalized_input(&call.name, &args);
    let key = if call.id.is_empty() { key } else { &call.id };
    let mut tool = ToolCall::new(key, canonical, input);
    tool.name = call.name.clone();
    if tool.target.is_empty() {
        tool.target = text_arg(&args, "toolSummary").unwrap_or_default();
    }
    if call.name == "call_mcp_tool" {
        tool = tool.with_kind(ToolKind::Other);
    }
    let output = step_output(step);
    if call.name == "invoke_subagent" {
        tool.child = output
            .as_deref()
            .and_then(first_conversation_id)
            .map(|id| ChildRef {
                file: Some(conversations.join(format!("{id}.db"))),
                id,
            });
    }
    if is_finished(step.status) {
        tool.finish(output, step_failed(step));
    }
    let started = metadata
        .started_at
        .as_ref()
        .or(metadata.created_at.as_ref())
        .and_then(|t| t.as_ms());
    let completed = metadata.completed_at.as_ref().and_then(|t| t.as_ms());
    tool.started_ms = started;
    tool.duration_ms = started
        .zip(completed)
        .map(|(start, end)| end - start)
        .filter(|ms| *ms >= 0);
    Some(tool)
}

fn is_finished(status: i32) -> bool {
    matches!(
        status,
        step_status::DONE
            | step_status::INVALID
            | step_status::CANCELED
            | step_status::ERROR
            | step_status::INTERRUPTED
    )
}

fn step_failed(step: &Step) -> bool {
    step.status != step_status::DONE
        || step
            .run_command
            .as_ref()
            .and_then(|command| command.exit_code)
            .is_some_and(|code| code != 0)
}

fn step_output(step: &Step) -> Option<String> {
    let text = if let Some(generic) = &step.generic {
        generic
            .result
            .as_ref()
            .map(|result| strip_timing_header(&result.result).to_string())
    } else if let Some(command) = &step.run_command {
        let full = command
            .combined_output
            .as_ref()
            .map(|output| output.full.clone())
            .unwrap_or_default();
        Some(if full.is_empty() {
            [command.stdout.as_str(), command.stderr.as_str()]
                .into_iter()
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            full
        })
    } else if let Some(search) = &step.search_web {
        Some(search.summary.clone())
    } else if let Some(view) = &step.view_file {
        Some(view.content.clone())
    } else if let Some(list) = &step.list_directory {
        Some(list.children.join("\n"))
    } else {
        step.code_action
            .as_ref()
            .map(|action| action.description.clone())
    };
    text.or_else(|| step.error.as_ref().map(error_text))
}

/// Generic results start with `Created At:`/`Completed At:` lines that the
/// Tool call row already shows as a duration.
fn strip_timing_header(result: &str) -> &str {
    let mut rest = result;
    for prefix in ["Created At: ", "Completed At: "] {
        if let Some(after) = rest.strip_prefix(prefix) {
            rest = after.split_once('\n').map(|(_, tail)| tail).unwrap_or("");
        }
    }
    rest
}

fn first_conversation_id(output: &str) -> Option<String> {
    let after = output.split("\"conversationId\"").nth(1)?;
    let id: String = after
        .trim_start_matches([':', ' ', '"'])
        .chars()
        .take_while(|c| c.is_ascii_hexdigit() || *c == '-')
        .collect();
    (!id.is_empty()).then_some(id)
}

fn text_arg(args: &Map<String, Value>, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// Antigravity's tool names and PascalCase arguments in the vocabulary the
/// shared classifier and edit extraction understand.
fn normalized_input(name: &str, args: &Map<String, Value>) -> (&'static str, Value) {
    let (canonical, input) = antigravity_input(name, args);
    (canonical, without_nulls(input))
}

fn antigravity_input(name: &str, args: &Map<String, Value>) -> (&'static str, Value) {
    let arg = |key: &str| text_arg(args, key);
    let replacements = |list: &str, old: &str, new: &str| -> Vec<Value> {
        args.get(list)
            .and_then(Value::as_array)
            .map(|chunks| {
                chunks
                    .iter()
                    .filter_map(|chunk| {
                        Some(json!({
                            "old_string": chunk.get(old)?.as_str()?,
                            "new_string": chunk.get(new)?.as_str()?,
                        }))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    match name {
        "run_command" => (
            "run_command",
            json!({ "command": arg("CommandLine"), "cwd": arg("Cwd") }),
        ),
        "read_file" | "view_file" => (
            "read_file",
            json!({
                "file_path": arg("Path").or_else(|| arg("AbsolutePath")),
                "start_line": args.get("StartLine"),
                "end_line": args.get("EndLine"),
            }),
        ),
        "edit_file" if args.contains_key("Edits") => (
            "multiedit",
            json!({ "file_path": arg("Path"), "edits": replacements("Edits", "Target", "Replacement") }),
        ),
        "edit_file" => (
            "edit",
            json!({
                "file_path": arg("Path"),
                "old_string": arg("Target"),
                "new_string": arg("Replacement"),
            }),
        ),
        "replace_file_content" => (
            "edit",
            json!({
                "file_path": arg("TargetFile"),
                "old_string": arg("TargetContent"),
                "new_string": arg("ReplacementContent"),
            }),
        ),
        "multi_replace_file_content" => (
            "multiedit",
            json!({
                "file_path": arg("TargetFile"),
                "edits": replacements("ReplacementChunks", "TargetContent", "ReplacementContent"),
            }),
        ),
        "write_file" | "write_to_file" => (
            "write",
            json!({
                "file_path": arg("Path").or_else(|| arg("TargetFile")),
                "content": arg("Content").or_else(|| arg("CodeContent")),
            }),
        ),
        "search_web" => (
            "web_search",
            json!({ "query": arg("query").or_else(|| arg("Query")), "domain": arg("domain") }),
        ),
        "list_dir" => ("ls", json!({ "path": arg("DirectoryPath") })),
        "invoke_subagent" => (
            "subagent",
            json!({
                "description": arg("TypeName").or_else(|| arg("toolSummary")),
                "prompt": arg("Prompt").or_else(|| {
                    args.get("Subagents")
                        .and_then(Value::as_array)
                        .and_then(|list| list.first())
                        .and_then(|first| first.get("Prompt"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                }),
            }),
        ),
        "call_mcp_tool" => (
            "mcp",
            json!({
                "name": format!(
                    "{}/{}",
                    arg("ServerName").unwrap_or_default(),
                    arg("ToolName").unwrap_or_default()
                ),
                "arguments": args.get("Arguments"),
            }),
        ),
        _ => {
            let mut rest = args.clone();
            rest.remove("toolSummary");
            rest.remove("toolAction");
            ("other", Value::Object(rest))
        }
    }
}

fn without_nulls(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(_, value)| !value.is_null())
                .collect(),
        ),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::antigravity::{conversation, Conversation};
    use crate::transcript::{EditChange, ToolStatus};

    fn reader(home: &Path) -> AntigravityReader {
        AntigravityReader::with_home(home.join(".gemini"))
    }

    #[test]
    fn lists_top_level_conversations_with_summary_titles() {
        let temp = tempfile::tempdir().unwrap();
        let parent = conversation(temp.path(), Conversation::parent()).unwrap();
        conversation(temp.path(), Conversation::child(&parent)).unwrap();

        let sessions = reader(temp.path()).list_sessions().unwrap();

        assert_eq!(sessions.len(), 1, "child conversations are not listed");
        let meta = &sessions[0];
        assert_eq!(meta.id, parent);
        assert_eq!(meta.custom_title.as_deref(), Some("Fix flaky retry test"));
        assert_eq!(meta.path.as_deref(), Some("/work/acme api"));
        assert_eq!(meta.git_branch.as_deref(), Some("fix/retry"));
        assert!(meta.created_at < meta.updated_at);
    }

    #[test]
    fn describes_conversations_missing_from_the_summaries() {
        let temp = tempfile::tempdir().unwrap();
        let id = conversation(temp.path(), Conversation::parent().unsummarized()).unwrap();

        let sessions = reader(temp.path()).list_sessions().unwrap();

        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, id);
        assert_eq!(sessions[0].custom_title, None);
        assert_eq!(
            sessions[0].summary.as_deref(),
            Some("The retry test fails one run in five, find out why")
        );
    }

    #[test]
    fn transcript_pairs_steps_into_turns_and_tool_calls() {
        let temp = tempfile::tempdir().unwrap();
        let id = conversation(temp.path(), Conversation::parent()).unwrap();
        let reader = reader(temp.path());
        let file = reader.file_for(&id).unwrap();

        let (_, transcript) = reader.parse_file(&file).unwrap();

        let roles: Vec<Role> = transcript.turns.iter().map(|turn| turn.role).collect();
        assert_eq!(roles, [Role::User, Role::Assistant]);
        let calls: Vec<&ToolCall> = transcript.tool_calls().collect();
        let kinds: Vec<ToolKind> = calls.iter().map(|call| call.kind).collect();
        assert_eq!(
            kinds,
            [
                ToolKind::Read,
                ToolKind::Command,
                ToolKind::Edit,
                ToolKind::SubAgent
            ]
        );
        let command = calls[1];
        assert_eq!(command.target, "cargo test retry");
        assert_eq!(command.status, ToolStatus::Failed, "exit code 101");
        assert_eq!(command.output.as_deref(), Some("test retry ... FAILED"));
        assert_eq!(command.duration_ms, Some(2_000));
        assert!(matches!(
            &calls[2].edits[0].change,
            EditChange::Replace { old, new } if old == "sleep(10)" && new == "sleep(backoff)"
        ));
        let child = calls[3].child.as_ref().expect("sub-agent links its child");
        assert!(child
            .file
            .as_ref()
            .is_some_and(|file| file.ends_with(format!("{}.db", child.id))));
        assert!(transcript.usage.is_some_and(|usage| usage.output == 120));
        let thinking = transcript.turns[1]
            .parts
            .iter()
            .any(|part| matches!(part, Part::Thinking { text, .. } if text.contains("timing")));
        assert!(thinking);
    }

    #[test]
    fn strips_timing_lines_from_generic_results() {
        assert_eq!(
            strip_timing_header("Created At: a\nCompleted At: b\nApplied 1 edit"),
            "Applied 1 edit"
        );
        assert_eq!(strip_timing_header("plain"), "plain");
    }

    #[test]
    fn reads_sqlite_summary_times() {
        assert_eq!(
            parse_sqlite_time("2026-05-21 07:05:14.385782+00:00"),
            Some(1_779_347_114_385)
        );
        assert_eq!(parse_sqlite_time("0001-01-01 00:00:00+00:00"), None);
    }

    #[test]
    fn decodes_percent_escaped_workspace_uris() {
        assert_eq!(
            path_from_uri("file:///Users/me/My%20Code").as_deref(),
            Some("/Users/me/My Code")
        );
    }
}
