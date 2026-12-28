use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

use super::{record_time, records, to_codex::Rollout};
use crate::{ConversationMeta, HistoryError, Result};

/// Messages, tool results and local notices on the selected Claude parent chain.
/// Other UUID-bearing rows (progress, attachments, etc.) can connect two messages.
pub(super) fn convert(
    writer: &mut Rollout<'_, '_>,
    meta: &ConversationMeta,
    created: i64,
) -> Result<()> {
    let mut parents = HashMap::new();
    let mut tip = None;
    let mut source_session = Value::Null;
    let mut entries: Vec<Value> = Vec::new();
    let mut streaming: Option<usize> = None;
    let index = crate::SessionIndexCache::new().find_entry_for_session(&meta.file);
    let mut title = meta
        .custom_title
        .clone()
        .or_else(|| index.as_ref()?.custom_title.clone());
    let mut summary = index.as_ref().and_then(|e| e.summary.clone());
    let mut branch = meta.git_branch.clone().or_else(|| index?.git_branch);
    for record in records(&meta.file)? {
        let mut v = record?;
        if let Some(session) = v["agent_history"].get("session") {
            source_session = session.clone();
        }
        if v["isSidechain"] == true {
            continue;
        }
        match v["type"].as_str() {
            Some("message_start") => {
                let role = v["message"]["role"]
                    .as_str()
                    .unwrap_or("assistant")
                    .to_owned();
                if !matches!(role.as_str(), "user" | "assistant") {
                    streaming = None;
                    continue;
                }
                if !v["message"].is_object() {
                    v["message"] = json!({});
                }
                v["type"] = json!(role);
                v["message"]["role"] = json!(role);
                if !v["message"]["content"].is_array() {
                    v["message"]["content"] = json!([]);
                }
                streaming = Some(entries.len());
            }
            Some(
                "content_block_start"
                | "content_block_delta"
                | "content_block_stop"
                | "message_delta",
            ) => {
                if let Some(entry) = streaming.and_then(|i| entries.get_mut(i)) {
                    update_stream(&mut entry["message"], &v);
                }
                continue;
            }
            Some("message_stop") => {
                streaming = None;
                continue;
            }
            _ => {}
        }
        if v["type"].is_null() || v["type"] == "message" {
            if let Some(role) = v["message"]["role"].as_str().or(v["role"].as_str()) {
                v["type"] = json!(role);
            }
        }
        let kind = v["type"].as_str().or(v["role"].as_str());
        if kind == Some("custom-title") {
            title = v["customTitle"].as_str().map(String::from);
        }
        if kind == Some("ai-title") && summary.is_none() {
            summary = v["aiTitle"].as_str().map(String::from);
        }
        if kind == Some("summary") {
            summary = v["summary"].as_str().map(String::from);
        }
        if let Some(uuid) = v["uuid"].as_str() {
            if let Some(parent) = v["parentUuid"].as_str().or(v["logicalParentUuid"].as_str()) {
                parents.insert(uuid.to_owned(), parent.to_owned());
            }
        }
        if matches!(kind, Some("user" | "assistant"))
            || (kind == Some("system")
                && (v["content"].is_string() || v["agent_history"]["codex"].is_object()))
        {
            if let Some(uuid) = v["uuid"].as_str() {
                tip = Some(uuid.to_owned());
            }
            if branch.is_none() {
                branch = v["gitBranch"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(String::from);
            }
            entries.push(v);
        }
    }

    let mut chain = HashSet::new();
    while let Some(uuid) = tip.take() {
        tip = parents.get(&uuid).cloned();
        if !chain.insert(uuid) {
            return Err(HistoryError::InvalidTransfer(
                "Cycle in Claude Code message history".into(),
            ));
        }
    }

    let header_time = source_session["timestamp"]
        .as_str()
        .filter(|s| crate::formatting::parse_rfc3339_ms(s).is_some())
        .map(str::to_owned)
        .unwrap_or_else(|| super::iso_timestamp(created));
    let git = source_session
        .get("git")
        .cloned()
        .unwrap_or_else(|| json!(branch.map(|b| json!({"branch": b}))));
    writer.header(&header_time, git, title, summary)?;
    for entry in entries {
        if entry.get("parentUuid").is_some()
            && chain.len() > 1
            && entry["uuid"].as_str().is_some_and(|id| !chain.contains(id))
        {
            continue;
        }
        let ts = record_time(&entry, created);
        let role = entry["type"]
            .as_str()
            .or(entry["role"].as_str())
            .unwrap_or("user");
        if role == "system" {
            if let Some(checkpoint) = entry["agent_history"].get("codex_compaction") {
                writer.compaction(&ts, checkpoint)?;
                continue;
            }
        }
        let body = entry.get("message").unwrap_or(&entry);
        let model = body["model"]
            .as_str()
            .or(entry["agent_history"]["model"].as_str());
        if let Some(original) = entry["agent_history"]
            .get("codex")
            .filter(|p| p.is_object())
        {
            writer.item(&ts, original.clone(), json!({"model":model}), false)?;
            continue;
        }
        let payloads = if role == "system" {
            vec![
                json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":format!("[Claude Code] {}", entry["content"].as_str().unwrap_or(""))}]}),
            ]
        } else {
            response_items(role, &body["content"])
        };

        // Preserve the original block grouping and provider-specific fields once, including
        // thinking signatures, tool error flags and usage. Never import source session IDs.
        let mut origin = json!({"type":role});
        for &key in super::CLAUDE_ENTRY_FIELDS {
            if let Some(value) = entry.get(key) {
                origin[key] = value.clone();
            }
        }
        if origin.get("message").is_none() && role != "system" {
            origin["message"] = json!({"role":role,"content":body["content"],"model":model});
        }
        for (index, payload) in payloads.into_iter().enumerate() {
            let mut extra = json!({"model":model});
            if index == 0 {
                extra["claude"] = origin.take();
            } else {
                extra["claude_continuation"] = json!(true);
            }
            let is_error = body["content"].as_array().is_some_and(|blocks| {
                blocks.iter().any(|b| {
                    b["type"] == "tool_result"
                        && b["tool_use_id"] == payload["call_id"]
                        && b["is_error"] == true
                })
            });
            writer.item(&ts, payload, extra, is_error)?;
        }
    }
    Ok(())
}

fn update_stream(message: &mut Value, event: &Value) {
    if event["type"] == "message_delta" {
        if let Some(fields) = event["delta"].as_object() {
            for key in ["stop_reason", "stop_sequence"] {
                if let Some(value) = fields.get(key) {
                    message[key] = value.clone();
                }
            }
        }
        if let Some(usage) = event["usage"].as_object() {
            if !message["usage"].is_object() {
                message["usage"] = json!({});
            }
            for (key, value) in usage {
                message["usage"][key] = value.clone();
            }
        }
        return;
    }
    let blocks = message["content"]
        .as_array_mut()
        .expect("message_start initializes content");
    let index = event["index"].as_u64().unwrap_or(0) as usize;
    if index == blocks.len() {
        blocks.push(json!({"type":"text","text":""}));
    }
    let Some(block) = blocks.get_mut(index) else {
        return;
    };
    match event["type"].as_str() {
        Some("content_block_start") => *block = event["content_block"].clone(),
        Some("content_block_delta") if block.is_object() => {
            let delta = &event["delta"];
            for key in ["text", "thinking", "signature", "partial_json"] {
                if let Some(part) = delta[key].as_str() {
                    if !block[key].is_string() {
                        block[key] = json!("");
                    }
                    if let Value::String(value) = &mut block[key] {
                        value.push_str(part);
                    }
                }
            }
        }
        Some("content_block_stop") => {
            if let Some(Value::String(raw)) =
                block.as_object_mut().and_then(|b| b.remove("partial_json"))
            {
                block["input"] =
                    serde_json::from_str(&raw).unwrap_or_else(|_| json!({"partial_json":raw}));
            }
        }
        _ => {}
    }
}

fn response_items(role: &str, content: &Value) -> Vec<Value> {
    let mut items = Vec::new();
    let mut parts = Vec::new();
    let blocks = content
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(content));
    let flush = |parts: &mut Vec<Value>, items: &mut Vec<Value>| {
        if !parts.is_empty() {
            items.push(json!({"type":"message","role":role,"content":std::mem::take(parts)}));
        }
    };
    for block in blocks {
        let item = match block["type"].as_str() {
            Some("tool_use" | "server_tool_use") => {
                json!({"type":"function_call","call_id":block["id"],"name":block["name"],"arguments":block["input"].to_string()})
            }
            Some("tool_result") => {
                let output = &block["content"];
                let output = if let Some(parts) = output.as_array() {
                    Value::Array(parts.iter().map(|b| content_part("user", b)).collect())
                } else {
                    json!(output.as_str().unwrap_or(""))
                };
                json!({"type":"function_call_output","call_id":block["tool_use_id"],"output":output})
            }
            Some("thinking" | "redacted_thinking") => {
                let summary: Vec<_> = block["thinking"]
                    .as_str()
                    .map(|s| json!({"type":"summary_text","text":s}))
                    .into_iter()
                    .collect();
                json!({"type":"reasoning","summary":summary})
            }
            _ => {
                parts.push(content_part(role, block));
                continue;
            }
        };
        flush(&mut parts, &mut items);
        items.push(item);
    }
    flush(&mut parts, &mut items);
    items
}

fn content_part(role: &str, block: &Value) -> Value {
    if block["type"] == "image" {
        let source = &block["source"];
        let url = match source["type"].as_str() {
            Some("base64") => source["data"]
                .as_str()
                .zip(source["media_type"].as_str())
                .map(|(data, mime)| format!("data:{mime};base64,{data}")),
            Some("url") => source["url"].as_str().map(String::from),
            _ => None,
        };
        if let Some(url) = url {
            return json!({"type":"input_image","image_url":url});
        }
    }
    let text = block
        .as_str()
        .or(block["text"].as_str())
        .map(String::from)
        .unwrap_or_else(|| block.to_string());
    json!({"type":if role == "assistant" { "output_text" } else { "input_text" }, "text":text})
}
