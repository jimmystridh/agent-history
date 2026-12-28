//! Codex rollout JSONL → Transcript.
//!
//! Recent rollouts carry structured `event_msg/item_completed` items (with
//! Codex's own command classification); older ones only `response_item`
//! records. Both are parsed side by side and the structured view wins when the
//! rollout has one.

use serde_json::{json, Value};

use crate::formatting::parse_rfc3339_ms;
use crate::injected::{self, UserRecord};
use crate::transcript::{
    edits_from_apply_patch, unwrap_shell, ChildRef, EditChange, FileEdit, Part, Role, TokenUsage,
    ToolCall, ToolKind, Transcript, TranscriptBuilder, TurnMeta,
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
    copied: TranscriptBuilder,
    items: TranscriptBuilder,
    legacy: TranscriptBuilder,
    header: CodexHeader,
    model: Option<String>,
    usage: Option<TokenUsage>,
    line_no: usize,
}

impl CodexParser {
    pub fn new() -> Self {
        Self {
            copied: TranscriptBuilder::new(),
            items: TranscriptBuilder::new(),
            legacy: TranscriptBuilder::new(),
            header: CodexHeader::default(),
            model: None,
            usage: None,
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
            ("response_item", _) => {
                self.read_response_item(payload_type, payload, timestamp_ms, v.get("agent_history"))
            }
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
        if let Some(usage) = self.usage {
            builder.set_usage(usage);
        }
        let mut transcript = builder.finish();
        // A resumed copy can start with our response items and end with
        // Codex's structured events. Only the latter have item_completed records.
        if self.copied.has_turns() {
            let mut prefix = self.copied.finish().turns;
            prefix.append(&mut transcript.turns);
            transcript.turns = prefix;
        }
        (self.header, transcript)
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
        let Some(total) = payload
            .get("info")
            .and_then(|info| info.get("total_token_usage"))
        else {
            return;
        };
        let field = |key: &str| total.get(key).and_then(Value::as_u64).unwrap_or(0);
        let cached = field("cached_input_tokens");
        self.usage = Some(TokenUsage {
            input: field("input_tokens").saturating_sub(cached),
            output: field("output_tokens") + field("reasoning_output_tokens"),
            cached,
        });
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
                call.exit_code = exit_code;
                call.finish(Some(text("aggregated_output").to_string()), failed);
                call.duration_ms = item
                    .get("duration")
                    .and_then(duration_ms)
                    .or_else(|| item["duration_ms"].as_i64())
                    .filter(|ms| *ms >= 0);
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
            Some(kind @ ("completed" | "failed" | "cancelled" | "interrupted")) => {
                if let Some(call) = self.items.tool_call_for_child_mut(&thread) {
                    let result = item
                        .get("result")
                        .or_else(|| item.get("message"))
                        .and_then(Value::as_str)
                        .map(String::from);
                    call.finish(result, kind != "completed");
                    call.completed_at(meta.timestamp_ms);
                }
            }
            _ => {}
        }
    }

    fn read_response_item(
        &mut self,
        payload_type: &str,
        p: &Value,
        timestamp_ms: Option<i64>,
        origin: Option<&Value>,
    ) {
        let text = |key: &str| p.get(key).and_then(Value::as_str).unwrap_or("");
        let key = p
            .get("call_id")
            .or_else(|| p.get("id"))
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(|| format!("line-{}", self.line_no));
        let mut assistant = self.meta(Role::Assistant, timestamp_ms);
        let user = self.meta(Role::User, timestamp_ms);
        let builder = if let Some(origin) = origin {
            assistant.model = origin["model"].as_str().map(String::from);
            &mut self.copied
        } else {
            &mut self.legacy
        };

        match payload_type {
            "message" => {
                let role = match text("role") {
                    "user" => Role::User,
                    "assistant" => Role::Assistant,
                    _ => return,
                };
                let body = content_text(p.get("content"));
                if role == Role::User {
                    push_user_record(builder, &key, &key, user, assistant, &body);
                    return;
                }
                if body.trim().is_empty() {
                    return;
                }
                builder.push(
                    &key,
                    role,
                    assistant,
                    Part::Text {
                        key: key.clone(),
                        text: body,
                    },
                );
            }
            "reasoning" => {
                let body = strings_or_texts(p.get("summary"));
                if !body.trim().is_empty() {
                    builder.push(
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
                if text("name") == "request_user_input_async" {
                    if let Some(questions) = input["questions"].as_array() {
                        let body = questions
                            .iter()
                            .filter_map(|q| {
                                let mut body = q["title"]
                                    .as_str()
                                    .or_else(|| q["question"].as_str())?
                                    .to_owned();
                                for option in q["options"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .filter_map(|o| o.as_str().or_else(|| o["label"].as_str()))
                                {
                                    body.push_str("\n- ");
                                    body.push_str(option);
                                }
                                Some(body)
                            })
                            .collect::<Vec<_>>()
                            .join("\n\n");
                        if !body.trim().is_empty() {
                            builder.push(
                                &key,
                                Role::Assistant,
                                assistant,
                                Part::Text {
                                    key: key.clone(),
                                    text: body,
                                },
                            );
                            return;
                        }
                    }
                }
                let call = ToolCall::new(&key, text("name"), input);
                builder.push(&key, Role::Assistant, assistant, Part::ToolCall(call));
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
                builder.push(&key, Role::Assistant, assistant, Part::ToolCall(call));
            }
            "local_shell_call" => {
                let command = command_string(p.get("action").and_then(|a| a.get("command")));
                let call = ToolCall::new(&key, "local_shell", json!({"command": command}));
                builder.push(&key, Role::Assistant, assistant, Part::ToolCall(call));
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
                builder.push(&key, Role::Assistant, assistant, Part::ToolCall(call));
            }
            "function_call_output" | "custom_tool_call_output" => {
                let (output, code, duration) = call_output(p.get("output"));
                if let Some(call) = builder.tool_call_mut(&key) {
                    let answers = input_answers(call, &output);
                    let failed = code.is_some_and(|code| code != 0);
                    call.exit_code = code;
                    call.duration_ms = duration.filter(|ms| *ms >= 0);
                    call.completed_at(timestamp_ms);
                    call.finish(
                        Some(output),
                        failed || origin.is_some_and(|v| v["tool_error"] == true),
                    );
                    for part in answers {
                        builder.push(&format!("{key}/reply"), Role::User, user.clone(), part);
                    }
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
        UserRecord::Prompt(text) => {
            if let Some(replies) = question_replies(key, &text) {
                for part in replies {
                    builder.push(turn_key, Role::User, meta.clone(), part);
                }
            } else {
                builder.push(
                    turn_key,
                    Role::User,
                    meta,
                    Part::Text {
                        key: key.into(),
                        text,
                    },
                );
            }
        }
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

fn input_answers(call: &ToolCall, output: &str) -> Vec<Part> {
    if call.name != "request_user_input" {
        return Vec::new();
    }
    let Ok(result) = serde_json::from_str::<Value>(output) else {
        return Vec::new();
    };
    call.input["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, item)| {
            let id = item["id"].as_str()?;
            let question = item["question"].as_str()?;
            let answer = result["answers"][id]["answers"]
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            (!question.trim().is_empty() && !answer.trim().is_empty()).then(|| Part::Answer {
                key: format!("{}/answer/{index}", call.key),
                question: question.into(),
                answer,
            })
        })
        .collect()
}

/// Decode only complete Codex reply records. Quoted examples and malformed messages stay intact.
fn question_replies(key: &str, text: &str) -> Option<Vec<Part>> {
    #[derive(serde::Deserialize)]
    struct Reply {
        question: String,
        answer: String,
    }
    let body = text
        .trim()
        .strip_prefix("<send_user_message_question_reply>")?
        .strip_suffix("</send_user_message_question_reply>")?;
    let replies = serde_json::from_str::<Vec<Reply>>(body).ok()?;
    if replies.is_empty()
        || replies
            .iter()
            .any(|r| r.question.trim().is_empty() || r.answer.trim().is_empty())
    {
        return None;
    }
    Some(
        replies
            .into_iter()
            .enumerate()
            .map(|(index, reply)| Part::Answer {
                key: format!("{key}/answer/{index}"),
                question: reply.question,
                answer: reply.answer,
            })
            .collect(),
    )
}

pub(crate) fn content_text(content: Option<&Value>) -> String {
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
fn call_output(output: Option<&Value>) -> (String, Option<i64>, Option<i64>) {
    let Some(raw) = output.and_then(Value::as_str) else {
        return (content_text(output), None, None);
    };
    if let Ok(parsed) = serde_json::from_str::<Value>(raw) {
        if let Some(text) = parsed.get("output").and_then(Value::as_str) {
            let metadata = parsed.get("metadata").unwrap_or(&parsed);
            let code = metadata["exit_code"].as_i64();
            let ms = metadata["duration_ms"].as_i64().or_else(|| {
                metadata["wall_time_seconds"]
                    .as_f64()
                    .map(|s| (s * 1000.).round() as i64)
            });
            return (text.into(), code, ms);
        }
    }
    // Parse only the Codex envelope. A command may itself print an exit code.
    if let Some((header, body)) = raw.split_once("\nOutput:\n") {
        if header.starts_with("Chunk ID: ")
            || header.starts_with("Wall time: ")
            || header.starts_with("Process exited with code ")
        {
            let code = header
                .lines()
                .find_map(|line| line.strip_prefix("Process exited with code ")?.parse().ok());
            let ms = header.lines().find_map(|line| {
                line.strip_prefix("Wall time: ")?
                    .strip_suffix(" seconds")?
                    .parse::<f64>()
                    .ok()
            });
            return (body.into(), code, ms.map(|s| (s * 1000.).round() as i64));
        }
    }
    (raw.into(), None, None)
}

/// The shell command inside a Codex code-mode script such as
/// `await tools.exec_command({cmd:"cargo test", …})`.
fn code_mode_command(script: &str) -> Option<String> {
    let raw = script.match_indices("cmd").find_map(|(idx, _)| {
        let value = script[idx + 3..]
            .trim_start_matches('"')
            .trim_start()
            .strip_prefix(':')?
            .trim_start();
        value.starts_with(['"', '\'', '`']).then_some(value)
    })?;
    if let Some(Ok(value)) = serde_json::Deserializer::from_str(raw)
        .into_iter::<String>()
        .next()
    {
        return Some(value);
    }
    let quote = raw.chars().next()?;
    let mut out = String::new();
    let mut escaped = false;
    for ch in raw.chars().skip(1) {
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
            (false, c) if c == quote => return Some(out),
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
    fn question_replies_decode_once_in_both_codex_formats() {
        let body = r#"<send_user_message_question_reply>
[{"answer":"I’ll wake it","question":"Can you wake it?","questionItemId":"[\"request_user_input_async\",\"call_1\",0]"},{"question":"When?","answer":"Now"}]
</send_user_message_question_reply>"#;
        let old=serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":body}]}}).to_string();
        let new=serde_json::json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":"t1","item":{"type":"UserMessage","id":"u","content":[{"type":"text","text":body}]}}}).to_string();
        for transcript in [parse(&[&old]), parse(&[&old, &new])] {
            assert_eq!(transcript.turns.len(), 1);
            let turn = &transcript.turns[0];
            assert_eq!(turn.role, Role::User);
            assert!(
                matches!(turn.parts.as_slice(),[Part::Answer{question,answer,..},Part::Answer{answer:next,..}] if question=="Can you wake it?" && answer=="I’ll wake it" && next=="Now")
            );
        }
        for text in [
            format!("Example: {body}"),
            body.replace("answer", "other"),
            body.replace("[{", "["),
        ] {
            assert!(question_replies("key", &text).is_none());
        }
    }

    #[test]
    fn replies_to_input_tools_match_questions_by_id() {
        let input =
            json!({"questions":[{"id":"one","question":"Which?"},{"id":"two","question":"When?"}]});
        let answers = json!({"answers":{"two":{"answers":["Now"]},"one":{"answers":["A","B"]}}});
        let ask = json!({"type":"response_item","payload":{"type":"function_call","name":"request_user_input","call_id":"c","arguments":input.to_string()}});
        let reply = json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"c","output":answers.to_string()}});
        let t = parse(&[&ask.to_string(), &reply.to_string()]);
        assert_eq!(t.turns.len(), 2);
        assert_eq!(t.turns[1].role, Role::User);
        assert_eq!(t.first_user_text(), Some("A, B"));
        assert!(t.searchable_text().any(|text| text == "When?"));
        assert!(
            matches!(&t.turns[1].parts[1],Part::Answer {question,answer,..} if question == "When?" && answer == "Now")
        );
    }

    #[test]
    fn shell_status_comes_from_the_envelope_not_printed_text() {
        let raw = json!("Chunk ID: abc\nWall time: 1.25 seconds\nProcess exited with code 7\nOutput:\nProcess exited with code 0");
        assert_eq!(
            call_output(Some(&raw)),
            ("Process exited with code 0".into(), Some(7), Some(1250))
        );
        let plain = json!("Process exited with code 4");
        assert_eq!(
            call_output(Some(&plain)),
            ("Process exited with code 4".into(), None, None)
        );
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
        assert_eq!(calls[0].exit_code, Some(0));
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
                cached: 60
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
