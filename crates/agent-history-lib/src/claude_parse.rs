//! Claude Code (and Droid, which shares its schema) JSONL → Transcript.

use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::formatting::normalize_role;
use crate::injected::{self, UserRecord};
use crate::reader::line_timestamp;
use crate::transcript::{
    ChildRef, Part, Role, TokenUsage, ToolCall, Transcript, TranscriptBuilder, TurnMeta,
};

/// Session-level fields discovered while parsing.
#[derive(Debug, Clone, Default)]
pub(crate) struct ClaudeHeader {
    pub summary: Option<String>,
    pub custom_title: Option<String>,
    pub ai_title: Option<String>,
    pub cwd: Option<String>,
    pub created_at: Option<i64>,
}

/// Feeds JSONL lines one at a time so the same parser serves full loads and
/// appended-bytes live tailing.
#[derive(Debug, Clone)]
pub(crate) struct ClaudeParser {
    builder: TranscriptBuilder,
    session_file: PathBuf,
    header: ClaudeHeader,
    current_model: Option<String>,
    seen_usage: HashSet<String>,
    stream: Option<(String, String)>,
    line_no: usize,
}

impl ClaudeParser {
    pub fn new(session_file: &Path) -> Self {
        Self {
            builder: TranscriptBuilder::new(),
            session_file: session_file.to_path_buf(),
            header: ClaudeHeader::default(),
            current_model: None,
            seen_usage: HashSet::new(),
            stream: None,
            line_no: 0,
        }
    }

    pub fn feed(&mut self, line: &str) {
        self.line_no += 1;
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return;
        };
        self.read_header(&v);

        let line_type = v.get("type").and_then(Value::as_str).unwrap_or("");
        match line_type {
            "message_start" => {
                self.flush_stream();
                self.stream = Some((format!("stream-{}", self.line_no), String::new()));
                return;
            }
            "content_block_start" | "content_block_delta" => {
                let text = v
                    .get("delta")
                    .or_else(|| v.get("content_block"))
                    .and_then(|d| d.get("text"))
                    .and_then(Value::as_str);
                if let (Some((_, buf)), Some(text)) = (self.stream.as_mut(), text) {
                    buf.push_str(text);
                }
                return;
            }
            "message_stop" => {
                self.flush_stream();
                return;
            }
            "system" if v.get("subtype").and_then(Value::as_str) == Some("compact_boundary") => {
                let key = self.line_key(&v);
                self.builder.push(
                    &key,
                    Role::Assistant,
                    TurnMeta::default(),
                    Part::Notice {
                        key: key.clone(),
                        text: "Context compacted".into(),
                    },
                );
                return;
            }
            _ => {}
        }

        // Only conversation records: newer Claude Code files also carry
        // `api-request-blob` replays of earlier messages, attachments, etc.
        if !matches!(line_type, "user" | "assistant" | "message" | "") {
            return;
        }
        if v.get("isMeta").and_then(Value::as_bool) == Some(true) {
            return;
        }
        if v.get("message").is_none() && v.get("role").is_none() && v.get("content").is_none() {
            return;
        }
        self.flush_stream();
        self.read_message(&v);
    }

    /// The Transcript so far, leaving the parser ready for more lines.
    pub fn snapshot(&self) -> Transcript {
        self.clone().finish().1
    }

    pub fn finish(mut self) -> (ClaudeHeader, Transcript) {
        self.flush_stream();
        (self.header, self.builder.finish())
    }

    fn read_header(&mut self, v: &Value) {
        match v.get("type").and_then(Value::as_str) {
            Some("summary") if self.header.summary.is_none() => {
                self.header.summary = v.get("summary").and_then(Value::as_str).map(String::from);
            }
            Some("ai-title") => {
                self.header.ai_title = v.get("aiTitle").and_then(Value::as_str).map(String::from);
            }
            Some("custom-title") => {
                self.header.custom_title = v
                    .get("customTitle")
                    .and_then(Value::as_str)
                    .map(String::from);
            }
            _ => {}
        }
        if self.header.cwd.is_none() {
            self.header.cwd = ["cwd", "workspace"]
                .iter()
                .find_map(|key| v.get(*key).and_then(Value::as_str))
                .map(String::from);
        }
        if self.header.created_at.is_none() {
            self.header.created_at = line_timestamp(v);
        }
    }

    fn line_key(&self, v: &Value) -> String {
        v.get("uuid")
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(|| format!("line-{}", self.line_no))
    }

    fn flush_stream(&mut self) {
        if let Some((key, text)) = self.stream.take() {
            if !text.trim().is_empty() {
                self.builder.push(
                    &key,
                    Role::Assistant,
                    TurnMeta::default(),
                    Part::Text {
                        key: key.clone(),
                        text: text.trim().to_string(),
                    },
                );
            }
        }
    }

    fn read_message(&mut self, v: &Value) {
        let message = v.get("message").unwrap_or(v);
        let role = match message
            .get("role")
            .or_else(|| v.get("type"))
            .and_then(Value::as_str)
            .map(normalize_role)
            .as_deref()
        {
            Some("user") => Role::User,
            _ => Role::Assistant,
        };
        if let Some(model) = message.get("model").and_then(Value::as_str) {
            if !model.is_empty() && !model.starts_with('<') {
                self.current_model = Some(model.to_string());
            }
        }
        self.read_usage(message);

        let key = self.line_key(v);
        let meta = TurnMeta {
            model: (role == Role::Assistant)
                .then(|| self.current_model.clone())
                .flatten(),
            timestamp_ms: line_timestamp(v),
        };
        let tool_use_result = v.get("toolUseResult");

        match message.get("content") {
            Some(Value::String(text)) => self.push_text(&key, role, meta, &key, text),
            Some(Value::Array(blocks)) => {
                for (index, block) in blocks.iter().enumerate() {
                    let part_key = format!("{key}:{index}");
                    self.read_block(&key, role, meta.clone(), &part_key, block, tool_use_result);
                }
            }
            _ => {}
        }
    }

    fn read_block(
        &mut self,
        turn_key: &str,
        role: Role,
        meta: TurnMeta,
        part_key: &str,
        block: &Value,
        tool_use_result: Option<&Value>,
    ) {
        let text_of = |key: &str| block.get(key).and_then(Value::as_str).unwrap_or("");
        match block.get("type").and_then(Value::as_str) {
            Some("text") => self.push_text(turn_key, role, meta, part_key, text_of("text")),
            Some("thinking") => {
                let text = text_of("thinking");
                if !text.trim().is_empty() {
                    self.builder.push(
                        turn_key,
                        Role::Assistant,
                        meta,
                        Part::Thinking {
                            key: part_key.into(),
                            text: text.trim().into(),
                        },
                    );
                }
            }
            Some("tool_use") => {
                let id = block.get("id").and_then(Value::as_str).unwrap_or(part_key);
                let name = block.get("name").and_then(Value::as_str).unwrap_or("tool");
                let input = block.get("input").cloned().unwrap_or(Value::Null);
                self.builder.push(
                    turn_key,
                    Role::Assistant,
                    meta,
                    Part::ToolCall(ToolCall::new(id, name, input)),
                );
            }
            Some("tool_result") => {
                let id = block
                    .get("tool_use_id")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let failed = block.get("is_error").and_then(Value::as_bool) == Some(true);
                let output = tool_result_text(block.get("content"))
                    .or_else(|| tool_use_result.and_then(stdout_and_stderr));
                let child = tool_use_result.and_then(|r| self.child_ref(r));
                let duration_ms = tool_use_result
                    .and_then(|r| r.get("totalDurationMs").or_else(|| r.get("durationMs")))
                    .and_then(Value::as_i64);
                if let Some(call) = self.builder.tool_call_mut(id) {
                    call.exit_code = tool_use_result
                        .and_then(|result| {
                            result.get("exitCode").or_else(|| result.get("exit_code"))
                        })
                        .and_then(Value::as_i64);
                    call.finish(
                        output,
                        failed || call.exit_code.is_some_and(|code| code != 0),
                    );
                    call.duration_ms = duration_ms.filter(|ms| *ms >= 0).or(call.duration_ms);
                    call.completed_at(meta.timestamp_ms);
                    if child.is_some() {
                        call.child = child;
                    }
                }
            }
            _ => {
                if let Some(text) = block.as_str() {
                    self.push_text(turn_key, role, meta, part_key, text);
                }
            }
        }
    }

    fn push_text(&mut self, turn_key: &str, role: Role, meta: TurnMeta, key: &str, text: &str) {
        if role == Role::User {
            match injected::classify(text) {
                UserRecord::Prompt(text) => self.builder.push(
                    turn_key,
                    role,
                    meta,
                    Part::Text {
                        key: key.into(),
                        text,
                    },
                ),
                UserRecord::Notice(text) => self.builder.push(
                    turn_key,
                    Role::Assistant,
                    TurnMeta {
                        model: None,
                        ..meta
                    },
                    Part::Notice {
                        key: key.into(),
                        text,
                    },
                ),
                UserRecord::Hidden => {}
            }
            return;
        }
        if text.trim().is_empty() {
            return;
        }
        self.builder.push(
            turn_key,
            role,
            meta,
            Part::Text {
                key: key.into(),
                text: text.to_string(),
            },
        );
    }

    fn read_usage(&mut self, message: &Value) {
        let Some(usage) = message.get("usage") else {
            return;
        };
        if let Some(id) = message.get("id").and_then(Value::as_str) {
            if !self.seen_usage.insert(id.to_string()) {
                return;
            }
        }
        let field = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
        self.builder.add_usage(TokenUsage {
            input: field("input_tokens") + field("cache_creation_input_tokens"),
            output: field("output_tokens"),
            cached: field("cache_read_input_tokens"),
        });
    }

    fn child_ref(&self, tool_use_result: &Value) -> Option<ChildRef> {
        let agent_id = tool_use_result.get("agentId").and_then(Value::as_str)?;
        let stem = self.session_file.file_stem()?;
        let file = self
            .session_file
            .with_file_name(stem)
            .join("subagents")
            .join(format!("agent-{agent_id}.jsonl"));
        Some(ChildRef {
            id: format!("agent-{agent_id}"),
            file: file.exists().then_some(file),
        })
    }
}

fn tool_result_text(content: Option<&Value>) -> Option<String> {
    match content? {
        Value::String(text) => Some(text.clone()),
        Value::Array(items) => {
            let texts: Vec<&str> = items
                .iter()
                .filter_map(|item| item.get("text").and_then(Value::as_str))
                .collect();
            (!texts.is_empty()).then(|| texts.join("\n"))
        }
        _ => None,
    }
}

fn stdout_and_stderr(result: &Value) -> Option<String> {
    let out: Vec<&str> = ["stdout", "stderr"]
        .iter()
        .filter_map(|key| result.get(*key).and_then(Value::as_str))
        .filter(|text| !text.trim().is_empty())
        .collect();
    (!out.is_empty()).then(|| out.join("\n"))
}

pub(crate) fn parse_claude_file(path: &Path) -> std::io::Result<(ClaudeHeader, Transcript)> {
    let file = std::io::BufReader::new(std::fs::File::open(path)?);
    let mut parser = ClaudeParser::new(path);
    for line in crate::formatting::lossy_lines(file) {
        parser.feed(&line);
    }
    Ok(parser.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::{ToolKind, ToolStatus};

    fn parse(lines: &[&str]) -> Transcript {
        let mut parser = ClaudeParser::new(Path::new("/nonexistent/session.jsonl"));
        for line in lines {
            parser.feed(line);
        }
        parser.finish().1
    }

    #[test]
    fn harness_records_read_as_what_the_person_did() {
        let transcript = parse(&[
            r#"{"type":"user","uuid":"a","message":{"role":"user","content":"<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args></command-args>"}}"#,
            r#"{"type":"user","uuid":"b","message":{"role":"user","content":"<local-command-stdout>Set model to Opus</local-command-stdout>"}}"#,
            r#"{"type":"user","uuid":"c","message":{"role":"user","content":"Port the parser"}}"#,
        ]);

        assert_eq!(
            transcript.first_user_text(),
            Some("Port the parser"),
            "a bare command is not the title"
        );
        let parts: Vec<&Part> = transcript.turns.iter().flat_map(|t| &t.parts).collect();
        assert!(matches!(parts[0], Part::Text { text, .. } if text == "/model"));
        assert!(matches!(parts[1], Part::Notice { text, .. } if text == "Set model to Opus"));
        assert_eq!(
            transcript.turns[1].role,
            Role::Assistant,
            "command output is not the person speaking"
        );
    }

    #[test]
    fn user_and_assistant_become_two_turns() {
        let transcript = parse(&[
            r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"List skills"}}"#,
            r#"{"type":"assistant","uuid":"a1","message":{"role":"assistant","model":"claude-x","content":[{"type":"text","text":"None."}]}}"#,
        ]);
        assert_eq!(transcript.turns.len(), 2);
        assert_eq!(transcript.turns[0].role, Role::User);
        assert_eq!(transcript.turns[1].model.as_deref(), Some("claude-x"));
        assert_eq!(transcript.first_user_text(), Some("List skills"));
    }

    #[test]
    fn tool_result_pairs_with_its_call_without_a_user_turn() {
        let transcript = parse(&[
            r#"{"type":"assistant","uuid":"a1","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo test"}}]}}"#,
            r#"{"type":"user","uuid":"u2","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"ok","is_error":false}]}}"#,
        ]);
        assert_eq!(transcript.turns.len(), 1, "tool result adds no user turn");
        let call = transcript.tool_calls().next().expect("one call");
        assert_eq!(call.kind, ToolKind::Command);
        assert_eq!(call.target, "cargo test");
        assert_eq!(call.status, ToolStatus::Succeeded);
        assert_eq!(call.output.as_deref(), Some("ok"));
    }

    #[test]
    fn failed_tool_result_falls_back_to_structured_stdout() {
        let transcript = parse(&[
            r#"{"type":"assistant","uuid":"a1","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"false"}}]}}"#,
            r#"{"type":"user","uuid":"u2","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","is_error":true}]},"toolUseResult":{"stdout":"hello","stderr":"warning"}}"#,
        ]);
        let call = transcript.tool_calls().next().expect("one call");
        assert_eq!(call.status, ToolStatus::Failed);
        assert_eq!(call.output.as_deref(), Some("hello\nwarning"));
    }

    #[test]
    fn unanswered_tool_call_stays_running() {
        let transcript = parse(&[
            r#"{"type":"assistant","uuid":"a1","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"a.rs"}}]}}"#,
        ]);
        let call = transcript.tool_calls().next().expect("one call");
        assert_eq!(call.status, ToolStatus::Running);
        assert_eq!(call.kind, ToolKind::Read);
    }

    #[test]
    fn usage_is_counted_once_per_message_id() {
        let line = r#"{"type":"assistant","uuid":"a1","message":{"id":"m1","role":"assistant","usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":100},"content":[{"type":"text","text":"x"}]}}"#;
        let transcript = parse(&[line, &line.replace("\"a1\"", "\"a2\"")]);
        assert_eq!(
            transcript.usage,
            Some(TokenUsage {
                input: 10,
                output: 5,
                cached: 100
            })
        );
    }

    #[test]
    fn meta_lines_and_thinking_are_handled() {
        let transcript = parse(&[
            r#"{"type":"user","isMeta":true,"uuid":"m","message":{"role":"user","content":"<caveat>"}}"#,
            r#"{"type":"assistant","uuid":"a1","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hmm"},{"type":"text","text":"done"}]}}"#,
        ]);
        assert_eq!(transcript.turns.len(), 1, "meta line skipped");
        assert!(matches!(
            transcript.turns[0].parts[0],
            Part::Thinking { .. }
        ));
    }

    #[test]
    fn task_result_links_child_session() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let session = dir.path().join("s1.jsonl");
        let child = dir
            .path()
            .join("s1")
            .join("subagents")
            .join("agent-abc.jsonl");
        std::fs::create_dir_all(child.parent().expect("parent")).expect("mkdir");
        std::fs::write(&child, "").expect("write child");

        let mut parser = ClaudeParser::new(&session);
        parser.feed(r#"{"type":"assistant","uuid":"a1","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Task","input":{"description":"Explore"}}]}}"#);
        parser.feed(r#"{"type":"user","uuid":"u2","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"found"}]},"toolUseResult":{"agentId":"abc","totalDurationMs":1200}}"#);
        let (_, transcript) = parser.finish();

        let call = transcript.tool_calls().next().expect("one call");
        assert_eq!(call.kind, ToolKind::SubAgent);
        assert_eq!(call.duration_ms, Some(1200));
        let link = call.child.as_ref().expect("child link");
        assert_eq!(link.id, "agent-abc");
        assert_eq!(link.file.as_deref(), Some(child.as_path()));
    }

    #[test]
    fn request_blob_replays_do_not_reopen_finished_calls() {
        let transcript = parse(&[
            r#"{"type":"assistant","uuid":"a1","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}"#,
            r#"{"type":"user","uuid":"u2","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"a"}]}}"#,
            r#"{"type":"api-request-blob","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}"#,
        ]);
        let calls: Vec<_> = transcript.tool_calls().collect();
        assert_eq!(calls.len(), 1, "replay ignored");
        assert_eq!(calls[0].status, ToolStatus::Succeeded);
    }

    #[test]
    fn legacy_streaming_events_become_text() {
        let transcript = parse(&[
            r#"{"type":"message_start","message":{"role":"assistant"}}"#,
            r#"{"type":"content_block_delta","delta":{"text":"hel"}}"#,
            r#"{"type":"content_block_delta","delta":{"text":"lo"}}"#,
            r#"{"type":"message_stop"}"#,
        ]);
        assert_eq!(transcript.last_assistant_text(), Some("hello"));
    }
}
