use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::Path;

use super::{iso_timestamp, message_time, role_name, write_line, Entry, CODEX_SESSION_CLI_VERSION};
use crate::codex_parse::content_text;
use crate::codex_store::CodexHome;
use crate::codex_write::{register_thread_with_provider, NewThread};
use crate::formatting::{parse_rfc3339_ms, single_line};
use crate::{ConversationMeta, HistoryError, Result, Role};

/// Values recorded while writing the actual branch, including its first prompt.
pub(super) struct RolloutIndex<'a> {
    id: &'a str,
    cwd: &'a str,
    provider: String,
    title: Option<String>,
    first_prompt: Option<String>,
    created_ms: i64,
    updated_ms: i64,
    pub count: usize,
}

impl RolloutIndex<'_> {
    pub fn register(
        &self,
        home: &CodexHome,
        meta: &ConversationMeta,
        rollout: &Path,
    ) -> Result<()> {
        if !home.state_db().try_exists()? {
            return Ok(());
        }
        let title = self
            .title
            .as_deref()
            .or_else(|| meta.title())
            .or(self.first_prompt.as_deref())
            .map(|s| single_line(s, 120))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Transferred from {} {}", meta.harness.badge(), meta.id));
        register_thread_with_provider(
            home,
            &NewThread {
                id: self.id,
                rollout,
                cwd: self.cwd,
                title: &title,
                first_user_message: self.first_prompt.as_deref().unwrap_or(&title),
                created_ms: self.created_ms,
                updated_ms: self.updated_ms,
            },
            &self.provider,
        )
    }
}

/// Codex resumes from response items, but its apps display the corresponding events.
pub(super) struct Rollout<'file, 'session> {
    file: &'file mut dyn Write,
    index: RolloutIndex<'session>,
    turn: Option<CodexTurn>,
    calls: HashMap<String, Value>,
}

impl<'file, 'session> Rollout<'file, 'session> {
    pub fn new(
        file: &'file mut dyn Write,
        home: &CodexHome,
        id: &'session str,
        cwd: &'session str,
        created_ms: i64,
    ) -> Result<Self> {
        Ok(Self {
            file,
            index: RolloutIndex {
                id,
                cwd,
                provider: codex_provider(home)?,
                created_ms,
                updated_ms: created_ms,
                title: None,
                first_prompt: None,
                count: 0,
            },
            turn: None,
            calls: HashMap::new(),
        })
    }

    pub fn header(
        &mut self,
        created: &str,
        git: Value,
        title: Option<String>,
        summary: Option<String>,
    ) -> Result<()> {
        let index = &mut self.index;
        write_line(
            self.file,
            json!({
                "timestamp": created,
                "type": "session_meta",
                "payload": {
                    "id": index.id,
                    "session_id": index.id,
                    "timestamp": created,
                    "cwd": index.cwd,
                    "originator": "codex_cli_rs",
                    "cli_version": CODEX_SESSION_CLI_VERSION,
                    "source": "cli",
                    "thread_source": "user",
                    "model_provider": index.provider,
                    "git": git
                },
                "agent_history": {"title":title,"summary":summary}
            }),
        )?;
        index.title = title.or(summary);
        Ok(())
    }

    pub fn transcript(&mut self, messages: Vec<Entry>, created_ms: i64) -> Result<()> {
        self.header(&iso_timestamp(created_ms), Value::Null, None, None)?;
        for (i, message) in messages.into_iter().enumerate() {
            let kind = if message.role == Role::User {
                "input_text"
            } else {
                "output_text"
            };
            let payload = json!({
                "type":"message", "role":role_name(message.role),
                "content":[{"type":kind, "text":message.content}]
            });
            self.item(
                &iso_timestamp(message_time(created_ms, i)),
                payload,
                json!({"model":message.model}),
                false,
            )?;
        }
        Ok(())
    }

    fn end_turn(&mut self) -> Result<()> {
        if let Some(turn) = self.turn.take() {
            turn.complete(self.file, self.index.updated_ms)?;
        }
        Ok(())
    }

    pub fn compaction(&mut self, ts: &str, checkpoint: &Value) -> Result<()> {
        write_line(
            self.file,
            json!({"type":"compacted","timestamp":ts,"payload":checkpoint}),
        )?;
        self.index.updated_ms = parse_rfc3339_ms(ts).unwrap_or(self.index.updated_ms);
        self.index.count += 1;
        Ok(())
    }

    pub fn item(&mut self, ts: &str, payload: Value, extra: Value, is_error: bool) -> Result<()> {
        let at = parse_rfc3339_ms(ts).unwrap_or(self.index.updated_ms);
        if payload["type"] == "message" && payload["role"] == "user" {
            self.end_turn()?;
        }
        if self.turn.is_none() {
            let turn = CodexTurn::start(at);
            write_line(self.file, turn.started_event())?;
            self.turn = Some(turn);
        }
        self.index.updated_ms = at;
        let event = self.display_event(&payload, is_error);
        let mut record = json!({"timestamp":ts,"type":"response_item","payload":payload});
        record["agent_history"] = extra;
        if is_error {
            record["agent_history"]["tool_error"] = json!(true);
        }
        write_line(self.file, record)?;
        if let Some(event) = event {
            write_line(
                self.file,
                json!({"timestamp":ts,"type":"event_msg","payload":event}),
            )?;
        }
        self.index.count += 1;
        Ok(())
    }

    fn display_event(&mut self, payload: &Value, is_error: bool) -> Option<Value> {
        let turn = self.turn.as_mut()?;
        match payload["type"].as_str()? {
            "message" if payload["role"] == "user" => {
                let text = content_text(payload.get("content"));
                if !text.trim().is_empty() && self.index.first_prompt.is_none() {
                    self.index.first_prompt = Some(text.clone());
                }
                let images: Vec<_> = payload["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|b| b["image_url"].as_str())
                    .collect();
                Some(json!({
                    "type":"user_message","message":text,"images":images,"local_images":[],
                    "audio":[],"local_audio":[],"text_elements":[]
                }))
            }
            "message" if payload["role"] == "assistant" => {
                let text = content_text(payload.get("content"));
                turn.last_agent_message = Some(text);
                Some(json!({
                    "type":"agent_message","message":turn.last_agent_message,
                    "phase":payload["phase"].as_str().unwrap_or("final_answer"),"memory_citation":null
                }))
            }
            "function_call" | "custom_tool_call" => {
                let args = payload["arguments"]
                    .as_str()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .unwrap_or_else(|| payload["input"].clone());
                let name = payload["name"].as_str().unwrap_or("tool");
                let id = payload["call_id"].as_str()?;
                let invocation = json!({"server":"agent-history","tool":name,"arguments":args});
                self.calls.insert(id.into(), invocation.clone());
                Some(
                    json!({"type":"mcp_tool_call_begin","turn_id":turn.id,"call_id":id,"invocation":invocation}),
                )
            }
            "function_call_output" | "custom_tool_call_output" => {
                let id = payload["call_id"].as_str()?;
                let invocation = self.calls.remove(id)?;
                let output = &payload["output"];
                let parts: Vec<_> = if let Some(blocks) = output.as_array() {
                    blocks.iter().map(tool_output_part).collect()
                } else {
                    vec![json!({"type":"text","text":output.as_str().unwrap_or_default()})]
                };
                Some(json!({
                    "type":"mcp_tool_call_end","turn_id":turn.id,"call_id":id,"invocation":invocation,
                    "result":{"Ok":{"content":parts,"isError":is_error}},"duration":{"secs":0,"nanos":0}
                }))
            }
            "reasoning" => {
                let text = content_text(payload.get("summary"));
                (!text.is_empty()).then(|| json!({"type":"agent_reasoning","text":text}))
            }
            _ => None,
        }
    }

    pub fn finish(mut self) -> Result<RolloutIndex<'session>> {
        self.end_turn()?;
        Ok(self.index)
    }
}

fn tool_output_part(block: &Value) -> Value {
    let url = block["image_url"].as_str();
    if let Some((mime, data)) = url.and_then(|s| s.strip_prefix("data:")?.split_once(";base64,")) {
        json!({"type":"image","mimeType":mime,"data":data})
    } else {
        json!({"type":"text","text":block["text"].as_str().or(url).unwrap_or_default()})
    }
}

fn codex_provider(home: &CodexHome) -> Result<String> {
    let path = home.root().join("config.toml");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok("openai".into()),
        Err(e) => return Err(e.into()),
    };
    let config = toml_edit::Document::parse(text).map_err(|_| {
        HistoryError::InvalidTransfer(format!(
            "Cannot read model_provider from {}",
            path.display()
        ))
    })?;
    let profile = config
        .get("profile")
        .and_then(toml_edit::Item::as_str)
        .and_then(|name| config.get("profiles")?.get(name));
    Ok(profile
        .and_then(|p| p.get("model_provider"))
        .or_else(|| config.get("model_provider"))
        .and_then(toml_edit::Item::as_str)
        .unwrap_or("openai")
        .to_owned())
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

    fn complete(self, file: &mut dyn Write, completed_ms: i64) -> Result<()> {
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
                    "duration_ms": completed_ms.saturating_sub(self.started_ms).max(0)
                }
            }),
        )
    }
}
