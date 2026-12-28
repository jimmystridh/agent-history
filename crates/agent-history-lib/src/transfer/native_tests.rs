use std::fs;
use std::path::Path;

use serde_json::{json, Value};
use tempfile::TempDir;

use super::{records, transfer_session_with_roots, TransferRoots};
use crate::{ChatReader, CodexReader, Harness, Part, Role, Transcript};

const TS: &str = "2026-03-04T05:06:07.123456Z";

fn roots(temp: &TempDir) -> TransferRoots {
    TransferRoots {
        claude_projects_dir: temp.path().join("projects"),
        codex_sessions_dir: temp.path().join("sessions"),
        claude_desktop_dir: temp.path().join("desktop"),
        droid_sessions_dir: temp.path().join("droid"),
    }
}

fn save(path: &Path, rows: &[Value]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let data: String = rows.iter().map(|row| format!("{row}\n")).collect();
    if path.extension().unwrap() == "zst" {
        fs::write(path, zstd::encode_all(data.as_bytes(), 1).unwrap()).unwrap();
    } else {
        fs::write(path, data).unwrap();
    }
}

fn read(path: &Path) -> Vec<Value> {
    records(path)
        .unwrap()
        .collect::<crate::Result<_>>()
        .unwrap()
}

fn codex(kind: &str, payload: Value) -> Value {
    json!({"type":kind,"payload":payload,"timestamp":TS})
}

fn response(role: &str, text: &str) -> Value {
    codex(
        "response_item",
        json!({"type":"message","role":role,"content":[{"type":if role == "assistant" { "output_text" } else { "input_text" },"text":text}]}),
    )
}

#[test]
fn native_claude_copy_preserves_branch_blocks_and_resumed_messages() {
    let temp = TempDir::new().unwrap();
    let roots = roots(&temp);
    let path = roots.claude_projects_dir.join("-work-app/source.jsonl");
    let row = |id: &str, parent: Option<&str>, msg: Value| {
        json!({"uuid":id,"parentUuid":parent,
        "type":msg["role"],"message":msg,"cwd":"/work/app","timestamp":TS,"gitBranch":"feature","sessionId":"source"})
    };
    let prompt = json!({"role":"user","content":[{"type":"text","text":"  Try 🐈\nnext line  "},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"YQ=="}}]});
    let invocation = json!({"role":"assistant","model":"claude-test","content":[
        {"type":"thinking","thinking":"Historical summary","signature":"original-signature"},
        {"type":"text","text":"Checking."},{"type":"tool_use","id":"t1","name":"Read","input":{"path":"a","limit":2}},
        {"type":"tool_use","id":"t2","name":"Read","input":{"path":"b"}}],"usage":{"input_tokens":11,"output_tokens":5}});
    let results = json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"a\nb"},
        {"type":"tool_result","tool_use_id":"t2","is_error":true,"content":[{"type":"text","text":"missing"}]}]});
    save(
        &path,
        &[
            row("1", None, prompt.clone()),
            row(
                "unused",
                Some("1"),
                json!({"role":"assistant","content":"abandoned branch"}),
            ),
            row("2", Some("1"), invocation.clone()),
            row("3", Some("2"), results.clone()),
            json!({"type":"custom-title","customTitle":"Tool checks","sessionId":"source"}),
        ],
    );
    let original = fs::read(&path).unwrap();
    fs::write(
        temp.path().join("config.toml"),
        "profile = 'work'\n[profiles.work]\nmodel_provider = 'team'",
    )
    .unwrap();
    let db = crate::codex_store::test_support::create_state_db(&crate::CodexHome::at(
        temp.path().to_owned(),
    ));
    let (meta, _) = ChatReader::parse_conversation_file(&path).unwrap();
    let cx =
        transfer_session_with_roots(&meta, &Transcript::default(), Harness::Codex, &roots).unwrap();
    assert_ne!(cx.new_id, meta.id);
    assert_eq!(fs::read(&path).unwrap(), original);
    let rows = read(&cx.new_path);
    assert_eq!(rows[0]["payload"]["model_provider"], "team");
    let (provider, title, preview): (String, String, String) = db
        .query_row(
            "SELECT model_provider, title, preview FROM threads WHERE id = ?1",
            [&cx.new_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(provider, "team");
    assert_eq!(title, "Tool checks");
    assert_eq!(preview, "  Try 🐈\nnext line  ");
    let items: Vec<_> = rows
        .iter()
        .filter(|v| v["type"] == "response_item")
        .map(|v| &v["payload"])
        .collect();
    assert_eq!(items.len(), 7);
    assert_eq!(items[0]["content"][0]["text"], "  Try 🐈\nnext line  ");
    assert_eq!(
        items[0]["content"][1]["image_url"],
        "data:image/png;base64,YQ=="
    );
    assert_eq!(
        serde_json::from_str::<Value>(items[3]["arguments"].as_str().unwrap()).unwrap(),
        invocation["content"][2]["input"]
    );
    assert_eq!(items[3]["call_id"], items[5]["call_id"]);
    assert_eq!(items[6]["output"][0]["text"], "missing");
    assert!(rows
        .iter()
        .any(|v| v["payload"]["type"] == "mcp_tool_call_end"
            && v["payload"]["result"]["Ok"]["isError"] == true));
    assert!(rows
        .iter()
        .filter(|v| v["type"] == "response_item")
        .all(|v| v["timestamp"] == TS));
    let (cx_meta, messages) = CodexReader::parse_file(&cx.new_path).unwrap();
    assert!(messages.turns.iter().any(|m| m.role == Role::Assistant
        && m.model.as_deref() == Some("claude-test")
        && m.parts.iter().any(|p| matches!(p, Part::ToolCall(call) if call.input["limit"] == 2 && call.output.as_deref() == Some("a\nb")))));
    assert!(messages.turns.iter().flat_map(|t| &t.parts).any(|p| matches!(p, Part::ToolCall(call) if call.key == "t2" && call.status == crate::ToolStatus::Failed)));
    let mut resumed = rows;
    resumed.push(codex("event_msg", json!({"type":"task_started"})));
    resumed.push(codex("event_msg", json!({"type":"item_completed","item":{"type":"AgentMessage","content":[{"type":"Text","text":"Continued in Codex"}]}})));
    resumed.push(response("assistant", "Continued in Codex"));
    save(&cx.new_path, &resumed);
    let (_, resumed) = CodexReader::parse_file(&cx.new_path).unwrap();
    assert_eq!(resumed.first_user_text(), Some("Try 🐈\nnext line"));
    assert_eq!(resumed.last_assistant_text(), Some("Continued in Codex"));
    let cc = transfer_session_with_roots(&cx_meta, &Transcript::default(), Harness::Claude, &roots)
        .unwrap();
    let rows = read(&cc.new_path);
    assert!(rows.iter().any(|v| v["customTitle"] == "Tool checks"));
    let entries: Vec<_> = rows.iter().filter(|v| v.get("message").is_some()).collect();
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[0]["message"], prompt);
    assert_eq!(entries[1]["message"], invocation);
    assert_eq!(entries[2]["message"], results);
    assert_eq!(
        entries[3]["message"]["content"][0]["text"],
        "Continued in Codex"
    );
    assert!(entries[0]["parentUuid"].is_null());
    assert!(entries
        .windows(2)
        .all(|pair| pair[0]["uuid"] == pair[1]["parentUuid"]));
    assert!(entries
        .iter()
        .all(|v| v["sessionId"] == cc.new_id && v["timestamp"] == TS));
}

#[test]
fn compressed_codex_copy_keeps_native_items_and_deduplicates_display_events() {
    let temp = TempDir::new().unwrap();
    let roots = roots(&temp);
    let path = temp.path().join("archived_sessions/rollout.jsonl.zst");
    let checkpoint = codex(
        "compacted",
        json!({"message":"","replacement_history":[response("assistant","checkpoint summary")["payload"]]}),
    );
    let inputs = vec![
        codex(
            "session_meta",
            json!({"id":"source","cwd":"/work/app","git":{"branch":"topic"}}),
        ),
        codex("turn_context", json!({"model":"gpt-test"})),
        codex("event_msg", json!({"type":"user_message","message":"hi"})),
        codex(
            "event_msg",
            json!({"type":"item_completed","item":{"type":"UserMessage","content":[{"type":"Text","text":"hi"}]}}),
        ),
        response("user", "hi"),
        response("developer", "project context"),
        codex(
            "response_item",
            json!({"type":"custom_tool_call","name":"apply_patch","call_id":"c","input":"original\npatch"}),
        ),
        codex(
            "event_msg",
            json!({"type":"item_completed","item":{"type":"AgentMessage","id":"c","content":[{"type":"Text","text":"Tool prompt"}]}}),
        ),
        codex(
            "response_item",
            json!({"type":"custom_tool_call_output","call_id":"c","output":[{"type":"input_text","text":"OK"},{"type":"input_image","image_url":"data:image/png;base64,YQ=="}]}),
        ),
        response("assistant", "done"),
        codex(
            "event_msg",
            json!({"type":"agent_message","message":"done"}),
        ),
        codex(
            "response_item",
            json!({"type":"reasoning","summary":[],"encrypted_content":"opaque","internal_chat_message_metadata_passthrough":{"create_time":1_700_000_000.123_456_7}}),
        ),
        checkpoint.clone(),
        codex(
            "event_msg",
            json!({"type":"user_message","message":"event-only turn"}),
        ),
    ];
    save(&path, &inputs);
    let original = fs::read(&path).unwrap();
    let (meta, _) = CodexReader::parse_file(&path).unwrap();
    let cc = transfer_session_with_roots(&meta, &Transcript::default(), Harness::Claude, &roots)
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), original);
    let rows = read(&cc.new_path);
    assert_eq!(rows.len(), 8);
    assert_eq!(rows[1]["type"], "system");
    let call = &rows[2]["message"]["content"][0];
    assert_eq!(call["type"], "tool_use");
    assert_eq!(call["name"], "apply_patch");
    assert_eq!(call["input"]["input"], "original\npatch");
    let output = &rows[3]["message"]["content"][0];
    assert_eq!(call["id"], output["tool_use_id"]);
    assert_eq!(output["content"][1]["source"]["data"], "YQ==");
    assert_eq!(rows[4]["message"]["model"], "gpt-test");
    let (meta, _) = ChatReader::parse_conversation_file(&cc.new_path).unwrap();
    let cx =
        transfer_session_with_roots(&meta, &Transcript::default(), Harness::Codex, &roots).unwrap();
    let payloads = |rows: Vec<Value>| {
        rows.into_iter()
            .filter(|v| v["type"] == "response_item")
            .map(|mut v| v["payload"].take())
            .collect::<Vec<_>>()
    };
    let mut expected = payloads(inputs);
    expected.push(response("user", "event-only turn")["payload"].clone());
    let returned = read(&cx.new_path);
    let checkpoint_index = returned.iter().position(|v| v == &checkpoint).unwrap();
    assert_eq!(
        returned[checkpoint_index - 1]["payload"]["type"],
        "reasoning"
    );
    assert_eq!(payloads(returned), expected);
}

#[test]
fn fork_reads_only_the_inherited_prefix_and_rejects_missing_or_invalid_history() {
    let temp = TempDir::new().unwrap();
    let roots = roots(&temp);
    let parent_id = crate::generate_uuid();
    let parent = temp
        .path()
        .join("archived_sessions")
        .join(format!("rollout-2026-03-04T05-06-07-{parent_id}.jsonl.zst"));
    save(
        &parent,
        &[
            codex("session_meta", json!({"id":parent_id})),
            response("user", "before fork"),
            response("assistant", "outside prefix"),
        ],
    );
    let path = roots.codex_sessions_dir.join("fork.jsonl");
    save(
        &path,
        &[
            codex(
                "session_meta",
                json!({"id":"child","cwd":"/work/app","history_base":{"thread_id":parent_id,"end_ordinal_exclusive":2}}),
            ),
            response("assistant", "new branch"),
        ],
    );
    let (meta, _) = CodexReader::parse_file(&path).unwrap();
    let copy =
        || transfer_session_with_roots(&meta, &Transcript::default(), Harness::Claude, &roots);
    let converted = copy().unwrap();
    let (_, messages) = ChatReader::parse_conversation_file(&converted.new_path).unwrap();
    assert_eq!(
        super::tests::texts(&messages)
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>(),
        ["before fork", "new branch"]
    );
    fs::remove_file(parent).unwrap();
    assert!(copy()
        .unwrap_err()
        .to_string()
        .contains("Missing inherited"));
    fs::write(
        &path,
        format!("{}\n{{malformed", response("user", "valid prefix")),
    )
    .unwrap();
    assert!(copy().unwrap_err().to_string().contains("line 2"));
    assert_eq!(
        fs::read_dir(converted.new_path.parent().unwrap())
            .unwrap()
            .count(),
        1,
        "failed copies must not publish files"
    );
}

#[test]
fn older_claude_stream_records_keep_text_tool_arguments_and_model() {
    let temp = TempDir::new().unwrap();
    let roots = roots(&temp);
    let path = roots.claude_projects_dir.join("-work-app/source.jsonl");
    save(
        &path,
        &[
            json!({"type":"user","cwd":"/work/app","message":{"role":"user","content":"check"}}),
            json!({"type":"message_start","timestamp":TS,"message":{"role":"assistant","model":"old-model","content":[]}}),
            json!({"type":"content_block_delta","index":0,"delta":{"text":"A streamed reply."}}),
            json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"read","name":"Read","input":{}}}),
            json!({"type":"content_block_delta","index":1,"delta":{"partial_json":"{\"file\":"}}),
            json!({"type":"content_block_delta","index":1,"delta":{"partial_json":"\"sample\"}"}}),
            json!({"type":"content_block_stop","index":1}),
            json!({"type":"message_stop"}),
        ],
    );
    let (meta, _) = ChatReader::parse_conversation_file(&path).unwrap();
    let copy =
        transfer_session_with_roots(&meta, &Transcript::default(), Harness::Codex, &roots).unwrap();
    let items: Vec<_> = read(&copy.new_path)
        .into_iter()
        .filter(|v| v["type"] == "response_item")
        .collect();
    assert_eq!(items.len(), 3);
    assert_eq!(
        items[1]["payload"]["content"][0]["text"],
        "A streamed reply."
    );
    assert_eq!(items[2]["payload"]["arguments"], r#"{"file":"sample"}"#);
    assert_eq!(items[2]["agent_history"]["model"], "old-model");
}

#[test]
fn desktop_copy_keeps_tools_from_codex_event_only_history() {
    let temp = TempDir::new().unwrap();
    let roots = crate::fixtures::build_fixture_home(temp.path(), 1_800_000_000_000).unwrap();
    let history = crate::AgentHistory::with_roots(roots);
    let source = history
        .list_sessions(Some(Harness::Codex))
        .into_iter()
        .find(|m| m.custom_title.as_deref() == Some("Fix flaky webhook signature test"))
        .unwrap();
    let done = history
        .copy_session(&source, super::Destination::ClaudeDesktop)
        .unwrap();
    assert!(done.desktop_link.unwrap().ends_with(&done.new_id));
    let (meta, transcript) = ChatReader::parse_conversation_file(&done.new_path).unwrap();
    assert_eq!(meta.custom_title, source.custom_title);
    let calls: Vec<_> = transcript
        .turns
        .iter()
        .flat_map(|t| &t.parts)
        .filter_map(|p| {
            if let Part::ToolCall(call) = p {
                Some(call)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(calls.len(), 5);
    assert_eq!(calls[2].status, crate::ToolStatus::Failed);
    assert!(calls[2].output.as_deref().unwrap().contains("FAILED"));
    assert!(calls[3].input["changes"].is_object());
}

#[test]
fn failed_codex_registration_removes_the_new_rollout() {
    let temp = TempDir::new().unwrap();
    let roots = roots(&temp);
    let path = roots.claude_projects_dir.join("-work-app/source.jsonl");
    save(
        &path,
        &[json!({"type":"user","cwd":"/work/app","message":{"role":"user","content":"check"}})],
    );
    let (meta, transcript) = ChatReader::parse_conversation_file(&path).unwrap();
    fs::write(temp.path().join("state_5.sqlite"), b"unrecognised database").unwrap();
    let result = super::copy_session(&meta, &transcript, super::Destination::Codex, &roots);
    assert!(result.is_err());
    assert!(path.exists());
    assert!(!walkdir::WalkDir::new(roots.codex_sessions_dir)
        .into_iter()
        .any(|e| e.unwrap().file_type().is_file()));
}

#[test]
fn claude_parent_cycle_is_refused_before_publishing_a_rollout() {
    let temp = TempDir::new().unwrap();
    let roots = roots(&temp);
    let path = roots.claude_projects_dir.join("-work-app/source.jsonl");
    save(
        &path,
        &[
            json!({"type":"user","uuid":"u","parentUuid":"u","message":{"role":"user","content":"check"}}),
        ],
    );
    let (meta, transcript) = ChatReader::parse_conversation_file(&path).unwrap();
    let error =
        super::copy_session(&meta, &transcript, super::Destination::Codex, &roots).unwrap_err();
    assert!(error.to_string().contains("Cycle"));
    assert!(!walkdir::WalkDir::new(roots.codex_sessions_dir)
        .into_iter()
        .any(|e| e.unwrap().file_type().is_file()));
}
