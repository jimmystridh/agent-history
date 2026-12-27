//! Codex rollout JSONL → Transcript.
//!
//! Recent rollouts carry structured `event_msg/item_completed` items (with
//! Codex's own command classification); older ones only `response_item`
//! records. Both are parsed side by side and the structured view wins when the
//! rollout has one.

use serde_json::{json, Value};
use std::collections::BTreeSet;

use crate::formatting::parse_rfc3339_ms;
use crate::injected::{self, UserRecord};
use crate::transcript::{
    edits_from_apply_patch, unwrap_shell, ChildRef, EditChange, FileEdit, Part, Role, TokenUsage,
    ToolCall, ToolKind, Transcript, TranscriptBuilder, TurnMeta, UsageRecord,
};

#[derive(Debug, Clone, Default)]
pub(crate) struct CodexHeader {
    pub id: Option<String>,
    pub cwd: Option<String>,
    pub created_at: Option<i64>,
    pub git_branch: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct CodexParser {
    items: TranscriptBuilder,
    legacy: TranscriptBuilder,
    header: CodexHeader,
    model: Option<String>,
    models_seen: BTreeSet<String>,
    usage: Option<TokenUsage>,
    usage_records: Vec<UsageRecord>,
    forked_from_parent: bool,
    inherited_usage: Option<TokenUsage>,
    line_no: usize,
}

impl CodexParser {
    pub fn new() -> Self {
        Self {
            items: TranscriptBuilder::new(),
            legacy: TranscriptBuilder::new(),
            header: CodexHeader::default(),
            model: None,
            models_seen: BTreeSet::new(),
            usage: None,
            usage_records: Vec::new(),
            forked_from_parent: false,
            inherited_usage: None,
            line_no: 0,
        }
    }

    pub fn feed(&mut self, line: &str) {
        self.line_no += 1;
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let line_type = v.get("type").and_then(Value::as_str).unwrap_or("");
        let payload = v.get("payload").unwrap_or(&Value::Null);
        let payload_type = payload.get("type").and_then(Value::as_str).unwrap_or("");
        let timestamp_ms = v
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(parse_rfc3339_ms);
        if self.header.created_at.is_none() {
            self.header.created_at = timestamp_ms;
        }

        match (line_type, payload_type) {
            ("session_meta", _) => self.read_session_meta(payload),
            ("turn_context", _) => {
                if let Some(model) = payload.get("model").and_then(Value::as_str) {
                    if !model.is_empty() {
                        self.model = Some(model.to_string());
                        self.models_seen.insert(model.to_string());
                    }
                }
            }
            ("event_msg", "item_completed") => {
                let turn = payload.get("turn_id").and_then(Value::as_str).unwrap_or("");
                if let Some(item) = payload.get("item") {
                    self.read_item(turn, item, timestamp_ms);
                }
            }
            ("event_msg", "token_count") => self.read_token_count(payload),
            ("response_item", _) => self.read_response_item(payload_type, payload, timestamp_ms),
            _ => {}
        }
    }

    /// The Transcript so far, leaving the parser ready for more lines.
    pub fn snapshot(&self) -> Transcript {
        self.clone().finish().1
    }

    pub fn finish(self) -> (CodexHeader, Transcript) {
        let mut builder = if self.items.has_turns() {
            self.items
        } else {
            self.legacy
        };
        if let Some(total_usage) = self.usage {
            let usage = if self.forked_from_parent {
                self.inherited_usage
                    .and_then(|inherited| subtract_usage(total_usage, inherited))
            } else {
                Some(total_usage)
            };
            let Some(usage) = usage else {
                // A fork's cumulative counter includes its parent. Without a
                // recoverable baseline, retaining it would double-count that
                // usage in the side chat.
                builder.set_usage_records(TokenUsage::default(), Vec::new());
                return (self.header, builder.finish());
            };

            let mut record_total = TokenUsage::default();
            for record in &self.usage_records {
                record_total.add(record.usage);
            }

            if self.forked_from_parent {
                if record_total == usage {
                    builder.set_usage_records(usage, self.usage_records);
                } else {
                    let model = (self.models_seen.len() == 1)
                        .then(|| self.models_seen.iter().next().cloned())
                        .flatten();
                    builder.set_usage_records(
                        usage,
                        vec![UsageRecord {
                            model,
                            usage,
                            context_tokens: None,
                        }],
                    );
                }
            } else if self.usage_records.is_empty() || record_total != usage {
                builder.clear_response_usage();
                let model = (self.models_seen.len() == 1)
                    .then(|| self.models_seen.iter().next().cloned())
                    .flatten();
                builder.set_usage_records(
                    usage,
                    vec![UsageRecord {
                        model,
                        usage,
                        context_tokens: None,
                    }],
                );
            } else {
                builder.set_usage_records(usage, self.usage_records);
            }
        }
        (self.header, builder.finish())
    }

    fn meta(&self, role: Role, timestamp_ms: Option<i64>) -> TurnMeta {
        TurnMeta {
            model: (role == Role::Assistant)
                .then(|| self.model.clone())
                .flatten(),
            timestamp_ms,
        }
    }

    fn read_session_meta(&mut self, payload: &Value) {
        let text = |key: &str| payload.get(key).and_then(Value::as_str).map(String::from);
        self.forked_from_parent |= text("forked_from_id").is_some_and(|id| !id.is_empty());
        if self.header.id.is_none() {
            self.header.id = text("id");
        }
        if self.header.cwd.is_none() {
            self.header.cwd = text("cwd");
        }
        if let Some(created) = text("timestamp").as_deref().and_then(parse_rfc3339_ms) {
            self.header.created_at = Some(created);
        }
        if self.header.git_branch.is_none() {
            self.header.git_branch = payload
                .get("git")
                .and_then(|git| git.get("branch"))
                .and_then(Value::as_str)
                .map(String::from);
        }
    }

    fn read_token_count(&mut self, payload: &Value) {
        let Some(info) = payload.get("info") else {
            return;
        };
        let Some(total) = info.get("total_token_usage") else {
            return;
        };
        let first_total = self.usage.is_none();
        let includes_reasoning = info
            .get("last_usage_includes_reasoning")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let total_usage = codex_usage(total, includes_reasoning);
        let previous_usage = self.usage.replace(total_usage);
        if previous_usage == Some(total_usage) {
            return;
        }

        let Some(last) = info.get("last_token_usage") else {
            return;
        };
        let usage = codex_usage(last, includes_reasoning);
        if first_total && self.forked_from_parent {
            self.inherited_usage = subtract_usage(total_usage, usage);
        }
        if !usage.is_empty() {
            let record = UsageRecord {
                model: self.model.clone(),
                usage,
                context_tokens: last.get("input_tokens").and_then(Value::as_u64),
            };
            self.items.add_response_usage(
                record.model.clone(),
                record.usage,
                record.context_tokens,
            );
            self.legacy.add_response_usage(
                record.model.clone(),
                record.usage,
                record.context_tokens,
            );
            self.usage_records.push(record);
        }
    }

    fn read_item(&mut self, turn: &str, item: &Value, timestamp_ms: Option<i64>) {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(|| format!("line-{}", self.line_no));
        let turn_key = format!("{turn}:{id}");
        let text = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or("");
        let assistant = self.meta(Role::Assistant, timestamp_ms);

        match item.get("type").and_then(Value::as_str).unwrap_or("") {
            "UserMessage" => {
                let body = content_text(item.get("content"));
                let meta = self.meta(Role::User, timestamp_ms);
                push_user_record(&mut self.items, &turn_key, &id, meta, assistant, &body);
            }
            "AgentMessage" => {
                let body = content_text(item.get("content"));
                if !body.trim().is_empty() {
                    self.items.push(
                        &turn_key,
                        Role::Assistant,
                        assistant,
                        Part::Text {
                            key: id,
                            text: body,
                        },
                    );
                }
            }
            "Reasoning" => {
                let body = strings_or_texts(item.get("summary_text"));
                if !body.trim().is_empty() {
                    self.items.push(
                        &turn_key,
                        Role::Assistant,
                        assistant,
                        Part::Thinking {
                            key: id,
                            text: body,
                        },
                    );
                }
            }
            "CommandExecution" => {
                let command = command_string(item.get("command"));
                let mut call = ToolCall::new(
                    &id,
                    "exec_command",
                    json!({"command": command, "cwd": text("cwd").trim_start_matches("file://")}),
                )
                .with_kind(parsed_command_kind(item.get("parsed_cmd"), &command));
                let exit_code = item.get("exit_code").and_then(Value::as_i64);
                let failed = text("status") != "completed" || exit_code.is_some_and(|c| c != 0);
                call.finish(Some(text("aggregated_output").to_string()), failed);
                call.duration_ms = item.get("duration").and_then(duration_ms);
                self.items
                    .push(&turn_key, Role::Assistant, assistant, Part::ToolCall(call));
            }
            "FileChange" => {
                let edits = file_change_edits(item.get("changes"));
                let target = edits.first().map(|e| e.path.clone()).unwrap_or_default();
                let mut call = ToolCall::new(&id, "apply_patch", Value::Null)
                    .with_kind(ToolKind::Edit)
                    .with_target(target);
                call.edits = edits;
                let output = [text("stdout"), text("stderr")].join("\n");
                call.finish(Some(output), text("status") != "completed");
                self.items
                    .push(&turn_key, Role::Assistant, assistant, Part::ToolCall(call));
            }
            "McpToolCall" => {
                let name = format!("{}.{}", text("server"), text("tool"));
                let input = item.get("arguments").cloned().unwrap_or(Value::Null);
                let mut call = ToolCall::new(&id, name, input).with_kind(ToolKind::Other);
                let output = item
                    .get("result")
                    .map(|result| content_text(result.get("content")));
                call.finish(output, text("status") != "completed");
                self.items
                    .push(&turn_key, Role::Assistant, assistant, Part::ToolCall(call));
            }
            "Extension" if text("kind") == "web.search" => {
                let query = item
                    .get("action")
                    .and_then(|a| a.get("queries"))
                    .and_then(Value::as_array)
                    .and_then(|q| q.first())
                    .and_then(Value::as_str)
                    .unwrap_or(text("query"))
                    .to_string();
                let mut call = ToolCall::new(&id, "web_search", json!({"query": query}))
                    .with_kind(ToolKind::Search);
                call.finish(None, false);
                self.items
                    .push(&turn_key, Role::Assistant, assistant, Part::ToolCall(call));
            }
            "ImageView" => {
                let path = text("path").trim_start_matches("file://").to_string();
                let mut call = ToolCall::new(&id, "view_image", json!({"path": path}))
                    .with_kind(ToolKind::Read);
                call.finish(None, false);
                self.items
                    .push(&turn_key, Role::Assistant, assistant, Part::ToolCall(call));
            }
            "SubAgentActivity" => self.read_sub_agent_activity(&turn_key, &id, item, assistant),
            "ContextCompaction" => self.items.push(
                &turn_key,
                Role::Assistant,
                assistant,
                Part::Notice {
                    key: id,
                    text: "Context compacted".into(),
                },
            ),
            _ => {}
        }
    }

    fn read_sub_agent_activity(&mut self, turn_key: &str, id: &str, item: &Value, meta: TurnMeta) {
        let thread = item
            .get("agent_thread_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        match item.get("kind").and_then(Value::as_str) {
            Some("started") => {
                let agent = item
                    .get("agent_path")
                    .and_then(Value::as_str)
                    .and_then(|p| p.rsplit('/').next())
                    .unwrap_or("agent")
                    .to_string();
                let mut call = ToolCall::new(id, "spawn_agent", json!({"name": agent}))
                    .with_kind(ToolKind::SubAgent);
                call.child = Some(ChildRef {
                    id: thread,
                    file: None,
                });
                self.items
                    .push(turn_key, Role::Assistant, meta, Part::ToolCall(call));
            }
            Some("completed") => {
                if let Some(call) = self.items.tool_call_for_child_mut(&thread) {
                    call.finish(None, false);
                }
            }
            _ => {}
        }
    }

    fn read_response_item(&mut self, payload_type: &str, p: &Value, timestamp_ms: Option<i64>) {
        let text = |key: &str| p.get(key).and_then(Value::as_str).unwrap_or("");
        let key = p
            .get("call_id")
            .or_else(|| p.get("id"))
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(|| format!("line-{}", self.line_no));
        let assistant = self.meta(Role::Assistant, timestamp_ms);

        match payload_type {
            "message" => {
                let role = match text("role") {
                    "user" => Role::User,
                    "assistant" => Role::Assistant,
                    _ => return,
                };
                let body = content_text(p.get("content"));
                let meta = self.meta(role, timestamp_ms);
                if role == Role::User {
                    push_user_record(&mut self.legacy, &key, &key, meta, assistant, &body);
                    return;
                }
                if body.trim().is_empty() {
                    return;
                }
                self.legacy.push(
                    &key,
                    role,
                    meta,
                    Part::Text {
                        key: key.clone(),
                        text: body,
                    },
                );
            }
            "reasoning" => {
                let body = strings_or_texts(p.get("summary"));
                if !body.trim().is_empty() {
                    self.legacy.push(
                        &key,
                        Role::Assistant,
                        assistant,
                        Part::Thinking {
                            key: key.clone(),
                            text: body,
                        },
                    );
                }
            }
            "function_call" => {
                let input = serde_json::from_str::<Value>(text("arguments")).unwrap_or(Value::Null);
                let call = ToolCall::new(&key, text("name"), input);
                self.legacy
                    .push(&key, Role::Assistant, assistant, Part::ToolCall(call));
            }
            "custom_tool_call" => {
                let raw = text("input");
                let call = match text("name") {
                    "apply_patch" => {
                        let mut call = ToolCall::new(&key, "apply_patch", Value::Null)
                            .with_kind(ToolKind::Edit);
                        call.edits = edits_from_apply_patch(raw);
                        call.target = call
                            .edits
                            .first()
                            .map(|e| e.path.clone())
                            .unwrap_or_default();
                        call
                    }
                    name => {
                        let command = code_mode_command(raw).unwrap_or_default();
                        ToolCall::new(&key, name, json!({"command": command}))
                    }
                };
                self.legacy
                    .push(&key, Role::Assistant, assistant, Part::ToolCall(call));
            }
            "local_shell_call" => {
                let command = command_string(p.get("action").and_then(|a| a.get("command")));
                let call = ToolCall::new(&key, "local_shell", json!({"command": command}));
                self.legacy
                    .push(&key, Role::Assistant, assistant, Part::ToolCall(call));
            }
            "web_search_call" => {
                let query = p
                    .get("action")
                    .and_then(|a| a.get("query"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let mut call = ToolCall::new(&key, "web_search", json!({"query": query}))
                    .with_kind(ToolKind::Search);
                call.finish(None, false);
                self.legacy
                    .push(&key, Role::Assistant, assistant, Part::ToolCall(call));
            }
            "function_call_output" | "custom_tool_call_output" => {
                let (output, failed) = call_output(p.get("output"));
                if let Some(call) = self.legacy.tool_call_mut(&key) {
                    call.finish(Some(output), failed);
                }
            }
            _ => {}
        }
    }
}

fn push_user_record(
    builder: &mut TranscriptBuilder,
    turn_key: &str,
    key: &str,
    meta: TurnMeta,
    notice_meta: TurnMeta,
    body: &str,
) {
    match injected::classify(body) {
        UserRecord::Prompt(text) => builder.push(
            turn_key,
            Role::User,
            meta,
            Part::Text {
                key: key.into(),
                text,
            },
        ),
        UserRecord::Notice(text) => builder.push(
            turn_key,
            Role::Assistant,
            notice_meta,
            Part::Notice {
                key: key.into(),
                text,
            },
        ),
        UserRecord::Hidden => {}
    }
}

fn content_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn strings_or_texts(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.as_str()
                        .or_else(|| item.get("text").and_then(Value::as_str))
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

fn command_string(command: Option<&Value>) -> String {
    match command {
        Some(Value::String(s)) => unwrap_shell(s).to_string(),
        Some(Value::Array(parts)) => {
            let words: Vec<&str> = parts.iter().filter_map(Value::as_str).collect();
            if words.len() == 3 && matches!(words[1], "-lc" | "-c") {
                words[2].to_string()
            } else {
                words.join(" ")
            }
        }
        _ => String::new(),
    }
}

fn parsed_command_kind(parsed: Option<&Value>, command: &str) -> ToolKind {
    let kinds: Vec<&str> = parsed
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("type").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    if kinds.is_empty() {
        return crate::transcript::classify_shell_command(command);
    }
    if kinds
        .iter()
        .any(|k| !matches!(*k, "read" | "search" | "list_files"))
    {
        ToolKind::Command
    } else if kinds.iter().any(|k| matches!(*k, "search" | "list_files")) {
        ToolKind::Search
    } else {
        ToolKind::Read
    }
}

fn duration_ms(duration: &Value) -> Option<i64> {
    let secs = duration.get("secs")?.as_i64()?;
    let nanos = duration.get("nanos").and_then(Value::as_i64).unwrap_or(0);
    Some(secs * 1000 + nanos / 1_000_000)
}

fn file_change_edits(changes: Option<&Value>) -> Vec<FileEdit> {
    let Some(changes) = changes.and_then(Value::as_object) else {
        return Vec::new();
    };
    changes
        .iter()
        .map(|(path, change)| {
            let field = |key: &str| change.get(key).and_then(Value::as_str).map(String::from);
            let change = match change.get("type").and_then(Value::as_str) {
                Some("delete") => EditChange::Delete,
                Some("add") => field("content")
                    .map(|content| EditChange::Write { content })
                    .or_else(|| field("unified_diff").map(|unified| EditChange::Diff { unified }))
                    .unwrap_or(EditChange::Write {
                        content: String::new(),
                    }),
                _ => EditChange::Diff {
                    unified: field("unified_diff").unwrap_or_default(),
                },
            };
            FileEdit {
                path: path.clone(),
                change,
            }
        })
        .collect()
}

/// Output text and failure of a `function_call_output`, whose `output` may be
/// plain text, `{output, metadata: {exit_code}}` JSON, or content items.
fn call_output(output: Option<&Value>) -> (String, bool) {
    match output {
        Some(Value::String(raw)) => match serde_json::from_str::<Value>(raw) {
            Ok(parsed) if parsed.get("output").is_some() => {
                let text = parsed
                    .get("output")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let failed = parsed
                    .get("metadata")
                    .and_then(|m| m.get("exit_code"))
                    .and_then(Value::as_i64)
                    .is_some_and(|code| code != 0);
                (text, failed)
            }
            _ => (raw.clone(), false),
        },
        other => (content_text(other), false),
    }
}

/// The shell command inside a Codex code-mode script such as
/// `await tools.exec_command({cmd:"cargo test", …})`.
fn code_mode_command(script: &str) -> Option<String> {
    let start = script.find("cmd:\"").map(|i| i + 5)?;
    let mut out = String::new();
    let mut escaped = false;
    for ch in script[start..].chars() {
        match (escaped, ch) {
            (true, 'n') => {
                out.push('\n');
                escaped = false;
            }
            (true, c) => {
                out.push(c);
                escaped = false;
            }
            (false, '\\') => escaped = true,
            (false, '"') => return Some(out),
            (false, c) => out.push(c),
        }
    }
    None
}

pub(crate) fn parse_codex_file(
    path: &std::path::Path,
) -> std::io::Result<(CodexHeader, Transcript)> {
    let mut parser = CodexParser::new();
    for line in crate::formatting::lossy_lines(crate::codex_store::rollout_lines(path)?) {
        parser.feed(&line);
    }
    Ok(parser.finish())
}

fn codex_usage(value: &Value, includes_reasoning: bool) -> TokenUsage {
    let field = |key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0);
    let cached = field("cached_input_tokens");
    let cache_write = field("cache_write_input_tokens");
    let reasoning = if includes_reasoning {
        0
    } else {
        field("reasoning_output_tokens")
    };
    TokenUsage {
        input: field("input_tokens")
            .saturating_sub(cached)
            .saturating_sub(cache_write),
        output: field("output_tokens").saturating_add(reasoning),
        cached,
        cache_write,
    }
}

fn subtract_usage(total: TokenUsage, inherited: TokenUsage) -> Option<TokenUsage> {
    Some(TokenUsage {
        input: total.input.checked_sub(inherited.input)?,
        output: total.output.checked_sub(inherited.output)?,
        cached: total.cached.checked_sub(inherited.cached)?,
        cache_write: total.cache_write.checked_sub(inherited.cache_write)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::ToolStatus;

    fn parse(lines: &[&str]) -> Transcript {
        let mut parser = CodexParser::new();
        for line in lines {
            parser.feed(line);
        }
        parser.finish().1
    }

    #[test]
    fn legacy_messages_and_function_calls_pair_by_call_id() {
        let transcript = parse(&[
            r#"{"type":"turn_context","payload":{"model":"gpt-x"}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"hello world"}]}}"#,
            r#"{"type":"response_item","payload":{"type":"function_call","name":"shell","call_id":"c1","arguments":"{\"command\":[\"bash\",\"-lc\",\"rg foo\"]}"}}"#,
            r#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"{\"output\":\"a.rs:1\",\"metadata\":{\"exit_code\":1}}"}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"hi there"}]}}"#,
        ]);
        assert_eq!(transcript.turns.len(), 2);
        assert_eq!(transcript.turns[1].model.as_deref(), Some("gpt-x"));
        let call = transcript.tool_calls().next().expect("call");
        assert_eq!(call.kind, ToolKind::Search);
        assert_eq!(call.target, "rg foo");
        assert_eq!(call.status, ToolStatus::Failed, "exit code 1");
        assert_eq!(call.output.as_deref(), Some("a.rs:1"));
    }

    #[test]
    fn injected_environment_context_is_not_a_user_turn() {
        let transcript = parse(&[
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>cwd</environment_context>"}]}}"#,
        ]);
        assert!(transcript.turns.is_empty());
    }

    #[test]
    fn structured_items_win_over_response_items() {
        let transcript = parse(&[
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"dup"}]}}"#,
            r#"{"type":"event_msg","payload":{"type":"item_completed","turn_id":"t1","item":{"type":"UserMessage","id":"u1","content":[{"type":"text","text":"fix it"}]}}}"#,
            r#"{"type":"event_msg","payload":{"type":"item_completed","turn_id":"t1","item":{"type":"CommandExecution","id":"e1","command":["/bin/zsh","-lc","sed -n 1,5p a.rs"],"cwd":"file:///repo","parsed_cmd":[{"type":"read"}],"status":"completed","aggregated_output":"x","exit_code":0,"duration":{"secs":2,"nanos":500000000}}}}"#,
            r#"{"type":"event_msg","payload":{"type":"item_completed","turn_id":"t1","item":{"type":"FileChange","id":"f1","changes":{"/repo/a.rs":{"type":"update","unified_diff":"@@\n-a\n+b\n"}},"status":"completed","stdout":"","stderr":""}}}"#,
            r#"{"type":"event_msg","payload":{"type":"item_completed","turn_id":"t1","item":{"type":"AgentMessage","id":"m1","content":[{"type":"Text","text":"done"}]}}}"#,
        ]);
        assert_eq!(transcript.first_user_text(), Some("fix it"));
        let calls: Vec<_> = transcript.tool_calls().collect();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].kind, ToolKind::Read);
        assert_eq!(calls[0].duration_ms, Some(2500));
        assert_eq!(calls[1].kind, ToolKind::Edit);
        assert_eq!(calls[1].diff_stats(), (1, 1));
        assert_eq!(transcript.last_assistant_text(), Some("done"));
    }

    #[test]
    fn sub_agent_start_links_child_and_completes() {
        let transcript = parse(&[
            r#"{"type":"event_msg","payload":{"type":"item_completed","turn_id":"t1","item":{"type":"SubAgentActivity","id":"s1","kind":"started","agent_thread_id":"child-1","agent_path":"/root/explorer"}}}"#,
            r#"{"type":"event_msg","payload":{"type":"item_completed","turn_id":"t1","item":{"type":"SubAgentActivity","id":"s2","kind":"completed","agent_thread_id":"child-1"}}}"#,
        ]);
        let call = transcript.tool_calls().next().expect("call");
        assert_eq!(call.kind, ToolKind::SubAgent);
        assert_eq!(call.target, "explorer");
        assert_eq!(call.status, ToolStatus::Succeeded);
        assert_eq!(call.child.as_ref().map(|c| c.id.as_str()), Some("child-1"));
    }

    #[test]
    fn token_count_excludes_cached_from_input() {
        let transcript = parse(&[
            r#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100,"cached_input_tokens":60,"output_tokens":7}}}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"x"}]}}"#,
        ]);
        assert_eq!(
            transcript.usage,
            Some(TokenUsage {
                input: 40,
                output: 7,
                cached: 60,
                cache_write: 0,
            })
        );
    }

    #[test]
    fn code_mode_exec_extracts_shell_command() {
        assert_eq!(
            code_mode_command(
                r#"const r = await tools.exec_command({cmd:"gh pr list \"x\"",yield_time_ms:1});"#
            ),
            Some("gh pr list \"x\"".to_string())
        );
    }
}
