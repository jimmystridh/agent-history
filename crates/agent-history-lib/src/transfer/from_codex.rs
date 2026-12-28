use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::path::Path;

use super::{record_time, records, write_line};
use crate::codex_parse::content_text;
use crate::codex_store::{rollout_lines, CodexHome};
use crate::{generate_uuid, CodexReader, ConversationMeta, HistoryError, Result};

struct Item {
    ts: String,
    payload: Value,
    model: Option<String>,
    source: Source,
}

enum Source {
    Response,
    OriginalClaude(Value),
    ClaudeContinuation,
    CompletedItem(Option<String>),
    LegacyEvent,
    Activity,
}

/// A paginated fork or revert stores only its own suffix. Each history_base
/// references an exclusive ordinal in an immutable rollout, possibly archived.
fn rollout_records(
    file: &Path,
    home: &CodexHome,
) -> Result<(Value, impl Iterator<Item = Result<Value>>)> {
    let mut segments = Vec::new();
    let mut source_session = Value::Null;
    let mut path = file.to_owned();
    let mut end = None;
    let reader = CodexReader::with_home(home.clone());
    loop {
        if segments.iter().any(|(seen, _)| seen == &path) {
            return Err(HistoryError::InvalidTransfer(format!(
                "Cycle in rollout history at {}",
                path.display()
            )));
        }
        let header = records(&path)?.next().transpose()?.unwrap_or_default();
        if segments.is_empty() && header["type"] == "session_meta" {
            let p = &header["payload"];
            source_session = json!({"timestamp":p.get("timestamp").unwrap_or(&header["timestamp"]),"git":p["git"]});
        }
        segments.push((path, end));
        let base = &header["payload"]["history_base"];
        if base.is_null() {
            break;
        }
        let Some((id, ordinal)) = base["thread_id"]
            .as_str()
            .zip(base["end_ordinal_exclusive"].as_u64())
        else {
            return Err(HistoryError::InvalidTransfer(
                "Invalid Codex history_base".into(),
            ));
        };
        end = Some(end.map_or(ordinal, |limit: u64| limit.min(ordinal)));
        if end == Some(0) {
            break;
        }
        path = reader.find_file_by_id(id).ok_or_else(|| {
            HistoryError::InvalidTransfer(format!("Missing inherited Codex rollout {id}"))
        })?;
    }

    let mut readers = Vec::new();
    for (path, end) in segments.into_iter().rev() {
        readers.push(
            records(&path)?
                .enumerate()
                .take_while(move |(n, record)| {
                    end.is_none_or(|end| {
                        record
                            .as_ref()
                            .map_or(true, |v| v["ordinal"].as_u64().unwrap_or(*n as u64) < end)
                    })
                })
                .map(|(_, record)| record),
        );
    }
    Ok((source_session, readers.into_iter().flatten()))
}

pub(super) fn convert(
    file: &mut dyn Write,
    meta: &ConversationMeta,
    id: &str,
    cwd: &str,
    created: i64,
    home: &CodexHome,
) -> Result<usize> {
    let (source_session, records) = rollout_records(&meta.file, home)?;
    let mut writer = ClaudeWriter {
        source_session,
        file,
        id,
        cwd,
        branch: String::new(),
        parent: None,
        count: 0,
    };
    let title = meta.custom_title.clone().or_else(|| {
        let reader = rollout_lines(&home.session_index()).ok()?;
        reader
            .lines()
            .map_while(std::result::Result::ok)
            .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
            .filter(|entry| entry["id"] == meta.id)
            .filter_map(|entry| entry["thread_name"].as_str().map(str::to_owned))
            .last()
    });
    if let Some(name) = title.as_ref() {
        write_line(
            writer.file,
            json!({"type":"custom-title","customTitle":name,"sessionId":id}),
        )?;
    }
    let mut turn = Vec::new();
    let mut model = None;
    for record in records {
        let mut v = record?;
        let ts = record_time(&v, created);
        let p = v["payload"].take();
        let kind = p["type"].as_str().unwrap_or("");
        match v["type"].as_str() {
            Some("session_meta") => {
                if title.is_none() {
                    if let Some(name) = v["agent_history"]["title"].as_str() {
                        write_line(
                            writer.file,
                            json!({"type":"custom-title","customTitle":name,"sessionId":id}),
                        )?;
                    }
                }
                if let Some(summary) = v["agent_history"]["summary"].as_str() {
                    write_line(
                        writer.file,
                        json!({"type":"summary","summary":summary,"sessionId":id}),
                    )?;
                }

                if let Some(branch) = p["git"]["branch"].as_str() {
                    writer.branch = branch.to_owned();
                }
            }
            Some("turn_context") => model = p["model"].as_str().map(String::from),
            Some("event_msg") if matches!(kind, "task_started" | "task_complete") => {
                writer.turn(&mut turn)?
            }
            Some("event_msg") if kind == "thread_name_updated" => {
                if let Some(name) = p["thread_name"].as_str() {
                    write_line(
                        writer.file,
                        json!({"type":"custom-title","customTitle":name,"sessionId":id}),
                    )?;
                }
            }
            Some("response_item") => {
                let continuation = v["agent_history"]["claude_continuation"] == true;
                // Keep continuations for matching mirror events. The first item carries the
                // entire original Claude message, including all of these blocks.
                let source = if continuation {
                    Source::ClaudeContinuation
                } else if let Some(original) = v["agent_history"].get_mut("claude") {
                    Source::OriginalClaude(original.take())
                } else {
                    Source::Response
                };
                let model = v["agent_history"]["model"]
                    .as_str()
                    .map(String::from)
                    .or_else(|| model.clone());
                if !matches!(kind, "additional_tools" | "configuration_update") {
                    turn.push(Item {
                        ts,
                        payload: p,
                        model,
                        source,
                    });
                }
            }
            Some("event_msg")
                if kind == "item_completed"
                    && !matches!(
                        p["item"]["type"].as_str(),
                        Some("UserMessage" | "AgentMessage")
                    ) =>
            {
                let mut payload = p;
                turn.push(Item {
                    ts,
                    payload: payload["item"].take(),
                    model: model.clone(),
                    source: Source::Activity,
                });
            }
            Some("event_msg") => {
                if let Some(payload) = message_event(&p) {
                    turn.push(Item {
                        ts,
                        payload,
                        model: model.clone(),
                        source: if kind == "item_completed" {
                            Source::CompletedItem(p["item"]["id"].as_str().map(String::from))
                        } else {
                            Source::LegacyEvent
                        },
                    });
                }
            }
            Some("compacted") => {
                writer.turn(&mut turn)?;
                let message = p["message"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Context compacted");
                writer.entry(
                    note("Codex compaction", message),
                    &ts,
                    json!({"codex_compaction":p}),
                )?;
            }
            _ => {}
        }
    }
    writer.turn(&mut turn)?;
    Ok(writer.count)
}

fn message_event(p: &Value) -> Option<Value> {
    let (role, content) = match p["type"].as_str()? {
        "user_message" => {
            let mut parts = vec![json!({"type":"input_text","text":p["message"].as_str()?})];
            if let Some(images) = p["images"].as_array() {
                parts.extend(
                    images
                        .iter()
                        .map(|url| json!({"type":"input_image","image_url":url})),
                );
            }
            ("user", parts)
        }
        "agent_message" => (
            "assistant",
            vec![json!({"type":"output_text","text":p["message"].as_str()?})],
        ),
        "item_completed" => {
            let role = match p["item"]["type"].as_str()? {
                "UserMessage" => "user",
                "AgentMessage" => "assistant",
                _ => return None,
            };
            let text_type = if role == "user" {
                "input_text"
            } else {
                "output_text"
            };
            let parts = p["item"]["content"]
                .as_array()?
                .iter()
                .map(|block| {
                    if let Some(url) = block.get("image_url") {
                        json!({"type":"input_image","image_url":url})
                    } else {
                        json!({"type":text_type, "text":block["text"]})
                    }
                })
                .collect();
            (role, parts)
        }
        _ => return None,
    };
    Some(json!({"type":"message","role":role,"content":content}))
}

fn message_key(p: &Value) -> Option<(String, String)> {
    (p["type"] == "message").then(|| {
        (
            p["role"].as_str().unwrap_or_default().into(),
            content_text(p.get("content")),
        )
    })
}

struct ClaudeWriter<'a> {
    source_session: Value,
    file: &'a mut dyn Write,
    id: &'a str,
    cwd: &'a str,
    branch: String,
    parent: Option<String>,
    count: usize,
}

impl ClaudeWriter<'_> {
    fn turn(&mut self, items: &mut Vec<Item>) -> Result<()> {
        // Legacy and paginated rollouts can mirror messages as UI events on either
        // side of the response item. Prefer the richer response, including attachments.
        let mut calls = HashSet::new();
        let mut has_reasoning = false;
        let mut responses = HashMap::new();
        let mut completed = HashMap::new();
        for item in items.iter() {
            if matches!(
                item.source,
                Source::Response | Source::OriginalClaude(_) | Source::ClaudeContinuation
            ) {
                if matches!(
                    item.payload["type"].as_str(),
                    Some(
                        "function_call"
                            | "custom_tool_call"
                            | "local_shell_call"
                            | "web_search_call"
                    )
                ) {
                    if let Some(id) = item.payload["call_id"]
                        .as_str()
                        .or(item.payload["id"].as_str())
                    {
                        calls.insert(id.to_owned());
                    }
                }
                has_reasoning |= item.payload["type"] == "reasoning";
            }
            if let Some(key) = message_key(&item.payload) {
                match item.source {
                    Source::Response | Source::OriginalClaude(_) | Source::ClaudeContinuation => {
                        *responses.entry(key).or_insert(0usize) += 1
                    }
                    Source::CompletedItem(_) => *completed.entry(key).or_insert(0usize) += 1,
                    Source::LegacyEvent | Source::Activity => {}
                }
            }
        }
        for (key, &n) in &responses {
            let count = completed.entry(key.clone()).or_default();
            *count = n.max(*count);
        }
        for item in items.drain(..) {
            let duplicates = match item.source {
                Source::Activity => {
                    let is_reasoning = item.payload["type"] == "Reasoning";
                    if (is_reasoning && !has_reasoning) || (!is_reasoning && calls.is_empty()) {
                        self.activity(&item)?;
                    }
                    continue;
                }
                Source::OriginalClaude(original) => {
                    self.entry(original, &item.ts, Value::Null)?;
                    continue;
                }
                Source::ClaudeContinuation => continue,
                Source::Response => None,
                Source::CompletedItem(id) => {
                    // Codex can display a tool's prompt as an AgentMessage
                    // with the call ID instead of a separate response.
                    if id.is_some_and(|id| calls.contains(&id)) {
                        continue;
                    }
                    message_key(&item.payload).and_then(|k| responses.get_mut(&k))
                }
                Source::LegacyEvent => {
                    message_key(&item.payload).and_then(|k| completed.get_mut(&k))
                }
            };
            if let Some(n) = duplicates.filter(|n| **n > 0) {
                *n -= 1;
                continue;
            }
            let entry = claude_entry(&item.payload, item.model.as_deref());
            let origin = json!({"codex":item.payload,"model":item.model});
            self.entry(entry, &item.ts, origin)?;
        }
        Ok(())
    }

    /// Some rollouts record only completed UI items. Keep their tools paired
    /// without inventing a second invocation when response items are available.
    fn activity(&mut self, item: &Item) -> Result<()> {
        let p = &item.payload;
        let model = item.model.as_deref();
        let (name, input, output) = match p["type"].as_str() {
            Some("Reasoning") => {
                let summary: Vec<_> = p["summary_text"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|s| s.as_str().or(s["text"].as_str()))
                    .map(|s| json!({"type":"summary_text","text":s}))
                    .collect();
                let reasoning = json!({"type":"reasoning","summary":summary});
                return self.entry(claude_entry(&reasoning, model), &item.ts, Value::Null);
            }
            Some("CommandExecution") => (
                "exec_command",
                json!({"command":p["command"], "cwd":p["cwd"]}),
                p["aggregated_output"].clone(),
            ),
            Some("FileChange") => (
                "apply_patch",
                json!({"changes":p["changes"]}),
                json!([&p["stdout"], &p["stderr"]]
                    .into_iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")),
            ),
            Some("McpToolCall") => (
                p["tool"].as_str().unwrap_or("tool"),
                p["arguments"].clone(),
                p["result"]["content"].clone(),
            ),
            _ => return Ok(()),
        };
        let id = p["id"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(generate_uuid);
        let call =
            json!({"type":"function_call","call_id":id,"name":name,"arguments":input.to_string()});
        self.entry(claude_entry(&call, model), &item.ts, Value::Null)?;
        let result = json!({"type":"function_call_output","call_id":id,"output":output});
        let mut fields = claude_entry(&result, model);
        if p["status"] == "failed" || p["exit_code"].as_i64().is_some_and(|code| code != 0) {
            fields["message"]["content"][0]["is_error"] = json!(true);
        }
        self.entry(fields, &item.ts, Value::Null)
    }

    fn entry(&mut self, mut fields: Value, ts: &str, origin: Value) -> Result<()> {
        let uuid = generate_uuid();
        let mut entry = json!({
            "parentUuid":self.parent,"uuid":uuid,"sessionId":self.id,"timestamp":ts,
            "isSidechain":false,"userType":"external","cwd":self.cwd,"version":"2.1.0","gitBranch":self.branch,
        });
        // Only transcript fields cross the boundary. All session and chain IDs belong
        // to the new copy, even when the source was previously converted by this app.
        for &key in super::CLAUDE_ENTRY_FIELDS {
            if let Some(v) = fields.get_mut(key) {
                entry[key] = v.take();
            }
        }
        if !origin.is_null() {
            entry["agent_history"] = origin;
        }
        if !self.source_session.is_null() {
            entry["agent_history"]["session"] = self.source_session.take();
        }
        write_line(self.file, entry)?;
        self.parent = Some(uuid);
        self.count += 1;
        Ok(())
    }
}

fn note(label: &str, text: &str) -> Value {
    json!({"type":"system","subtype":"informational","level":"info","isMeta":true,"content":format!("[{label}] {text}")})
}

fn claude_entry(p: &Value, model: Option<&str>) -> Value {
    let kind = p["type"].as_str().unwrap_or("item");
    let (role, content) = match kind {
        "message" => {
            let role = p["role"].as_str().unwrap_or("unknown");
            if !matches!(role, "user" | "assistant") {
                return note(&format!("Codex {role}"), &content_text(p.get("content")));
            }
            (role, claude_content(&p["content"]))
        }
        "function_call" | "custom_tool_call" | "local_shell_call" => {
            let input = match kind {
                "function_call" => p["arguments"]
                    .as_str()
                    .and_then(|a| serde_json::from_str::<Value>(a).ok())
                    .filter(Value::is_object)
                    .unwrap_or_else(|| json!({"arguments":p["arguments"]})),
                "local_shell_call" => p["action"].clone(),
                _ => json!({"input":p["input"]}),
            };
            let name = p["name"].as_str().unwrap_or("shell");
            let name = if let Some(ns) = p["namespace"].as_str() {
                format!("{ns}__{name}")
            } else {
                name.into()
            };
            let name: String = name
                .chars()
                .take(64)
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let id = p["call_id"].as_str().or(p["id"].as_str());
            (
                "assistant",
                json!([{"type":"tool_use","id":id,"name":name,"input":input}]),
            )
        }
        "function_call_output" | "custom_tool_call_output" => {
            let content = claude_content(&p["output"]);
            (
                "user",
                json!([{"type":"tool_result","tool_use_id":p["call_id"],"content":content}]),
            )
        }
        "reasoning" => {
            let text = content_text(p.get("summary"));
            if text.is_empty() {
                return note("Codex reasoning", "No readable summary");
            }
            (
                "assistant",
                json!([{"type":"text","text":format!("[Reasoning summary]\n{text}")}]),
            )
        }
        "agent_message" => return note("Codex agent message", &content_text(p.get("content"))),
        _ => return note(&format!("Codex {kind}"), "Stored in transcript metadata"),
    };
    let body = if role == "assistant" {
        json!({"role":role,"content":content,"id":format!("msg_{}",generate_uuid().replace('-', "")),
            "type":"message","model":model.unwrap_or("unknown"),"stop_reason":null,"stop_sequence":null,
            "usage":{"input_tokens":0,"output_tokens":0}})
    } else {
        json!({"role":role,"content":content})
    };
    json!({"type":role,"message":body})
}

fn claude_content(content: &Value) -> Value {
    let Some(parts) = content.as_array() else {
        return if content.is_null() {
            json!("")
        } else if content.is_string() {
            content.clone()
        } else {
            json!(content.to_string())
        };
    };
    Value::Array(
        parts
            .iter()
            .map(|part| {
                if let Some(url) = part["image_url"].as_str() {
                    let source = if let Some((mime, data)) = url
                        .strip_prefix("data:")
                        .and_then(|s| s.split_once(";base64,"))
                    {
                        json!({"type":"base64","media_type":mime,"data":data})
                    } else {
                        json!({"type":"url","url":url})
                    };
                    json!({"type":"image","source":source})
                } else {
                    let text = part["text"].as_str().map(str::to_owned).unwrap_or_else(|| {
                        format!("[Codex {}]", part["type"].as_str().unwrap_or("content"))
                    });
                    json!({"type":"text","text":text})
                }
            })
            .collect(),
    )
}
