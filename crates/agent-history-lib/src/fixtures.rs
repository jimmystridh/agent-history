//! A fake home directory with history from every Harness, for demos,
//! screenshots and tests. Covers every Part, every Tool kind, Child
//! Sessions, archives, git worktrees, a Session with no Working directory and
//! one with hundreds of Tool calls.

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::codex_store::{CodexHome, CODEX_STATE_SCHEMA};
use crate::error::Result;
use crate::paths::{archive_root_dir, encode_path_to_dir_name};
use crate::unified::HistoryRoots;

pub mod antigravity;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// Builds the fixture home under `home` with times relative to `now_ms`.
pub fn build_fixture_home(home: &Path, now_ms: i64) -> Result<HistoryRoots> {
    let roots = HistoryRoots::under_home(home);
    let code = Code::create(home)?;
    claude(&roots, &code, now_ms)?;
    codex(&roots, &code, now_ms)?;
    droid(&roots, &code, now_ms)?;
    opencode(&roots, &code, now_ms)?;
    antigravity(home, &code, now_ms)?;
    Ok(roots)
}

fn antigravity(home: &Path, code: &Code, now_ms: i64) -> Result<()> {
    use antigravity::Conversation;
    let start_ms = now_ms - 2 * HOUR;
    let parent = antigravity::conversation(
        home,
        Conversation::parent().in_workspace(&code.api, start_ms),
    )?;
    antigravity::conversation(
        home,
        Conversation::child(&parent).in_workspace(&code.api, start_ms),
    )?;
    Ok(())
}

/// Working directories the fixture Sessions ran in.
struct Code {
    api: String,
    api_billing: String,
    api_worktree: String,
    design: String,
    scratch: String,
}

impl Code {
    fn create(home: &Path) -> Result<Self> {
        let root = home.join("code");
        let api = root.join("acme-api");
        let design = root.join("design-system");
        let scratch = root.join("scratch");
        let worktree = root.join("acme-api-worktrees").join("retry-backoff");
        for dir in [
            api.join(".git"),
            api.join("services/billing"),
            design.join(".git"),
            scratch.clone(),
            worktree.clone(),
        ] {
            fs::create_dir_all(dir)?;
        }
        let private = api.join(".git/worktrees/retry-backoff");
        fs::create_dir_all(&private)?;
        fs::write(private.join("commondir"), "../..\n")?;
        fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", private.display()),
        )?;
        let text = |path: PathBuf| path.display().to_string();
        Ok(Self {
            api_billing: text(api.join("services/billing")),
            api: text(api),
            api_worktree: text(worktree),
            design: text(design),
            scratch: text(scratch),
        })
    }
}

fn iso(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn write_jsonl(path: &Path, lines: &[Value]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = File::create(path)?;
    for line in lines {
        writeln!(file, "{line}")?;
    }
    Ok(())
}

/// Lines of a Claude Code (or Droid) session file, with ids and timestamps
/// filled in.
struct ClaudeLog {
    lines: Vec<Value>,
    cwd: Option<String>,
    session_id: String,
    clock: i64,
    next_id: usize,
    message_type: &'static str,
}

impl ClaudeLog {
    fn new(session_id: &str, cwd: Option<&str>, start_ms: i64) -> Self {
        Self {
            lines: Vec::new(),
            cwd: cwd.map(String::from),
            session_id: session_id.into(),
            clock: start_ms,
            next_id: 0,
            message_type: "",
        }
    }

    fn droid(session_id: &str, cwd: &str, start_ms: i64, title: &str) -> Self {
        let mut log = Self::new(session_id, Some(cwd), start_ms);
        log.message_type = "message";
        log.lines.push(json!({
            "type": "session_start", "id": session_id, "cwd": cwd, "title": title,
            "timestamp": iso(start_ms),
        }));
        log
    }

    fn id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}-{}-{}", self.session_id, self.next_id)
    }

    fn record(&mut self, role: &str, message: Value, extra: Value) {
        self.clock += 20_000;
        let uuid = self.id("u");
        let mut line = json!({
            "type": if self.message_type.is_empty() { role } else { self.message_type },
            "uuid": uuid,
            "sessionId": self.session_id,
            "timestamp": iso(self.clock),
            "message": message,
        });
        if let Some(cwd) = &self.cwd {
            line["cwd"] = json!(cwd);
        }
        if let (Value::Object(line), Value::Object(extra)) = (&mut line, extra) {
            line.extend(extra);
        }
        self.lines.push(line);
    }

    fn user(&mut self, text: &str) -> &mut Self {
        self.record("user", json!({"role": "user", "content": text}), json!({}));
        self
    }

    fn assistant(&mut self, blocks: Vec<Value>) -> &mut Self {
        let id = self.id("msg");
        self.record(
            "assistant",
            json!({
                "id": id, "role": "assistant", "model": "claude-opus-5-5",
                "content": blocks,
                "usage": {"input_tokens": 1800, "output_tokens": 420, "cache_read_input_tokens": 24000},
            }),
            json!({}),
        );
        self
    }

    fn say(&mut self, text: &str) -> &mut Self {
        self.assistant(vec![json!({"type": "text", "text": text})])
    }

    fn think(&mut self, text: &str) -> &mut Self {
        self.assistant(vec![json!({"type": "thinking", "thinking": text})])
    }

    /// A tool call and its result.
    fn tool(&mut self, name: &str, input: Value, output: &str, failed: bool) -> &mut Self {
        self.tool_with_result(name, input, output, failed, json!({}))
    }

    fn tool_with_result(
        &mut self,
        name: &str,
        input: Value,
        output: &str,
        failed: bool,
        tool_use_result: Value,
    ) -> &mut Self {
        let call_id = self.id("toolu");
        self.assistant(vec![
            json!({"type": "tool_use", "id": call_id, "name": name, "input": input}),
        ]);
        let extra = if tool_use_result.as_object().is_some_and(|o| !o.is_empty()) {
            json!({"toolUseResult": tool_use_result})
        } else {
            json!({})
        };
        self.record(
            "user",
            json!({"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": call_id, "content": output, "is_error": failed}
            ]}),
            extra,
        );
        self
    }

    fn compacted(&mut self) -> &mut Self {
        self.clock += 20_000;
        self.lines.push(json!({
            "type": "system", "subtype": "compact_boundary", "timestamp": iso(self.clock),
            "content": "Conversation compacted",
        }));
        self
    }

    fn title(&mut self, title: &str) -> &mut Self {
        self.lines
            .push(json!({"type": "custom-title", "customTitle": title}));
        self
    }

    fn write(&self, path: &Path) -> Result<()> {
        write_jsonl(path, &self.lines)
    }
}

fn claude(roots: &HistoryRoots, code: &Code, now: i64) -> Result<()> {
    let projects = &roots.claude_projects;
    let file_for = |cwd: &str, id: &str| {
        projects
            .join(encode_path_to_dir_name(cwd))
            .join(format!("{id}.jsonl"))
    };

    let retry = "5f0c3a1e-8d2b-4c7a-9e11-0a7d2f6b4c01";
    let mut log = ClaudeLog::new(retry, Some(&code.api_billing), now - 2 * HOUR);
    log.user("The billing client gives up on the first 503. Add retries with exponential backoff, capped at 5 attempts.")
        .think("I should find where the HTTP client is built, check whether a retry helper already exists, then add backoff with jitter.")
        .tool("Grep", json!({"pattern": "fn send_invoice", "path": "src"}), "src/client.rs:42:    pub async fn send_invoice(&self, invoice: &Invoice) -> Result<Receipt> {", false)
        .tool("Read", json!({"file_path": format!("{}/src/client.rs", code.api_billing)}), "pub struct BillingClient {\n    http: reqwest::Client,\n    base: Url,\n}\n", false)
        .tool("Glob", json!({"pattern": "**/retry*.rs"}), "No files found", false)
        .tool_with_result(
            "Task",
            json!({"description": "Survey retry helpers", "prompt": "Find any existing retry or backoff helpers in the workspace.", "subagent_type": "Explore"}),
            "No shared retry helper exists; `notifications` hand-rolls a loop in src/push.rs.",
            false,
            json!({"agentId": "a91f", "totalDurationMs": 48_000}),
        )
        .say("There's no shared helper, so I'll add a small `retry` module and use it from `send_invoice`.")
        .tool("Write", json!({"file_path": format!("{}/src/retry.rs", code.api_billing), "content": "use std::time::Duration;\n\npub fn backoff(attempt: u32) -> Duration {\n    let base = 100u64 << attempt.min(6);\n    Duration::from_millis(base + fastrand::u64(0..base / 2))\n}\n"}), "File created", false)
        .tool("Edit", json!({
            "file_path": format!("{}/src/client.rs", code.api_billing),
            "old_string": "        let response = self.http.post(url).json(invoice).send().await?;\n",
            "new_string": "        let mut attempt = 0;\n        let response = loop {\n            match self.http.post(url.clone()).json(invoice).send().await {\n                Ok(r) if r.status() != 503 || attempt == 4 => break r,\n                _ => tokio::time::sleep(retry::backoff(attempt)).await,\n            }\n            attempt += 1;\n        };\n",
        }), "The file has been updated.", false)
        .tool("Bash", json!({"command": "cargo test -p billing", "description": "Run billing tests"}), "error[E0433]: failed to resolve: use of undeclared crate `fastrand`", true)
        .tool("Bash", json!({"command": "cargo add fastrand -p billing && cargo test -p billing"}), "test result: ok. 18 passed; 0 failed", false)
        .tool("TodoWrite", json!({"todos": [{"content": "Add retry module", "status": "completed"}, {"content": "Retry send_invoice on 503", "status": "completed"}]}), "Todos updated", false)
        .say("Done. `send_invoice` now retries 503s up to 5 times with exponential backoff and jitter:\n\n- `src/retry.rs` — `backoff(attempt)` returns 100ms·2ⁿ plus up to 50% jitter\n- `src/client.rs` — the request loop\n\nAll 18 billing tests pass.")
        .title("Retry billing client on 503");
    let retry_file = file_for(&code.api_billing, retry);
    log.write(&retry_file)?;
    let mut explorer = ClaudeLog::new("agent-a91f", Some(&code.api), now - 2 * HOUR + 2 * MINUTE);
    explorer
        .user("Find any existing retry or backoff helpers in the workspace.")
        .tool(
            "Grep",
            json!({"pattern": "retry|backoff", "path": "."}),
            "services/notifications/src/push.rs:17:    for attempt in 0..3 {",
            false,
        )
        .tool(
            "Read",
            json!({"file_path": format!("{}/services/notifications/src/push.rs", code.api)}),
            "for attempt in 0..3 {\n    if send().await.is_ok() { break }\n}",
            false,
        )
        .say("No shared retry helper exists; `notifications` hand-rolls a loop in src/push.rs.");
    explorer.write(
        &retry_file
            .with_file_name(retry)
            .join("subagents")
            .join("agent-a91f.jsonl"),
    )?;

    let audit = "7b2e9f40-1c3d-4e5f-8a6b-2c9d0e1f3a02";
    let mut log = ClaudeLog::new(audit, Some(&code.design), now - 26 * HOUR);
    log.user("Audit every icon component for an accessible name and fix the ones missing one.");
    for index in 0..130 {
        let icon = format!("src/icons/Icon{index:03}.tsx");
        log.tool(
            "Read",
            json!({"file_path": format!("{}/{icon}", code.design)}),
            "export const Icon = (props) => <svg {...props} />",
            false,
        )
        .tool(
            "Grep",
            json!({"pattern": "aria-label", "path": icon.clone()}),
            "",
            false,
        )
        .tool(
            "Edit",
            json!({
                "file_path": format!("{}/{icon}", code.design),
                "old_string": "<svg {...props} />",
                "new_string": "<svg role=\"img\" aria-label={props.label} {...props} />",
            }),
            "The file has been updated.",
            false,
        )
        .tool(
            "Bash",
            json!({"command": format!("pnpm vitest run {icon}")}),
            "✓ 1 test passed",
            false,
        );
    }
    log.compacted()
        .say("All 130 icons now set `role=\"img\"` and an `aria-label`; their tests pass.");
    log.write(&file_for(&code.design, audit))?;

    let worktree = "9c4d1e2f-3a5b-4c6d-8e7f-0a1b2c3d4e03";
    let mut log = ClaudeLog::new(worktree, Some(&code.api_worktree), now - 5 * HOUR);
    log.user("Rebase this branch on main and resolve conflicts.")
        .tool("Bash", json!({"command": "git rebase origin/main"}), "CONFLICT (content): Merge conflict in src/client.rs", true)
        .tool("Edit", json!({"file_path": format!("{}/src/client.rs", code.api_worktree), "old_string": "<<<<<<< HEAD\nlet a = 1;\n=======\nlet a = 2;\n>>>>>>> main\n", "new_string": "let a = 2;\n"}), "The file has been updated.", false)
        .tool("Bash", json!({"command": "git add -A && git rebase --continue"}), "Successfully rebased and updated refs/heads/retry-backoff.", false)
        .say("Rebased onto main; the only conflict was in `src/client.rs`.");
    log.write(&file_for(&code.api_worktree, worktree))?;

    let no_cwd = "2e3f4a5b-6c7d-4e8f-9a0b-1c2d3e4f5a04";
    let mut log = ClaudeLog::new(no_cwd, None, now - 9 * DAY);
    log.user("What's the difference between a mutex and a semaphore?")
        .say("A **mutex** admits one holder at a time and is owned by whoever locked it. A **semaphore** counts permits, so up to *n* holders can proceed, and any thread may release.");
    log.write(&projects.join("-").join(format!("{no_cwd}.jsonl")))?;

    let archived = "4a5b6c7d-8e9f-4a0b-8c1d-2e3f4a5b6c05";
    let mut log = ClaudeLog::new(archived, Some(&code.scratch), now - 40 * DAY);
    log.user("Sketch a CLI that prints the weather.")
        .tool("Write", json!({"file_path": format!("{}/weather.py", code.scratch), "content": "print('sunny')\n"}), "File created", false)
        .say("A one-line placeholder is in `weather.py`.");
    let archive = archive_root_dir(projects);
    log.write(
        &archive
            .join(encode_path_to_dir_name(&code.scratch))
            .join(format!("{archived}.jsonl")),
    )?;
    Ok(())
}

struct CodexThread<'a> {
    id: &'a str,
    cwd: &'a str,
    start_ms: i64,
    title: &'a str,
    name: Option<&'a str>,
    branch: Option<&'a str>,
    archived: bool,
}

fn codex(roots: &HistoryRoots, code: &Code, now: i64) -> Result<()> {
    let home = CodexHome::at(roots.codex_home.clone());
    fs::create_dir_all(home.root())?;
    let mut connection = Connection::open(home.state_db())?;
    let tx = connection.transaction()?;
    tx.execute_batch(CODEX_STATE_SCHEMA)?;

    let webhook = CodexThread {
        id: "01a2b3c4-0000-7000-8000-00000000c001",
        cwd: &code.api,
        start_ms: now - 50 * MINUTE,
        title: "The webhook signature test fails about one run in ten.",
        name: Some("Fix flaky webhook signature test"),
        branch: Some("fix/webhook-flake"),
        archived: false,
    };
    let child = CodexThread {
        id: "01a2b3c4-0000-7000-8000-00000000c002",
        cwd: &code.api,
        start_ms: now - 45 * MINUTE,
        title: "Check whether the signing clock is mocked.",
        name: None,
        branch: Some("fix/webhook-flake"),
        archived: false,
    };
    let tokens = CodexThread {
        id: "01a2b3c4-0000-7000-8000-00000000c003",
        cwd: &code.design,
        start_ms: now - 20 * DAY,
        title: "Rename color tokens to the new scale.",
        name: Some("Color token rename"),
        branch: Some("main"),
        archived: true,
    };

    let item = |turn: &str, value: Value| json!({"type": "event_msg", "payload": {"type": "item_completed", "turn_id": turn, "item": value}});
    let webhook_lines = vec![
        item(
            "t1",
            json!({"type": "UserMessage", "id": "c1-u1", "content": [{"type": "text", "text": webhook.title}]}),
        ),
        item(
            "t1",
            json!({"type": "Reasoning", "id": "c1-r1", "summary_text": ["The test signs a payload with `now()` and verifies it later; a second boundary between the two would explain one-in-ten failures."]}),
        ),
        item(
            "t1",
            json!({"type": "CommandExecution", "id": "c1-e1", "command": ["/bin/zsh", "-lc", "rg -n \"fn verify_signature\" src"], "parsed_cmd": [{"type": "search"}], "status": "completed", "aggregated_output": "src/webhooks/verify.rs:12:pub fn verify_signature(", "exit_code": 0, "duration": {"secs": 0, "nanos": 180_000_000}}),
        ),
        item(
            "t1",
            json!({"type": "CommandExecution", "id": "c1-e2", "command": ["/bin/zsh", "-lc", "sed -n 1,60p src/webhooks/verify.rs"], "parsed_cmd": [{"type": "read"}], "status": "completed", "aggregated_output": "pub fn verify_signature(body: &[u8], header: &str) -> bool {\n    let ts = Utc::now().timestamp();\n", "exit_code": 0, "duration": {"secs": 0, "nanos": 40_000_000}}),
        ),
        item(
            "t1",
            json!({"type": "SubAgentActivity", "id": "c1-s1", "kind": "started", "agent_thread_id": child.id, "agent_path": "/root/clock-check"}),
        ),
        item(
            "t1",
            json!({"type": "SubAgentActivity", "id": "c1-s2", "kind": "completed", "agent_thread_id": child.id}),
        ),
        item(
            "t1",
            json!({"type": "CommandExecution", "id": "c1-e3", "command": ["/bin/zsh", "-lc", "cargo test webhooks -- --test-threads 1"], "parsed_cmd": [{"type": "unknown"}], "status": "failed", "aggregated_output": "test webhooks::signature_roundtrip ... FAILED\nassertion failed: verify_signature(&body, &header)", "exit_code": 101, "duration": {"secs": 14, "nanos": 0}}),
        ),
        item(
            "t1",
            json!({"type": "FileChange", "id": "c1-f1", "status": "completed", "changes": {format!("{}/src/webhooks/verify.rs", code.api): {"type": "update", "unified_diff": "@@ -10,3 +10,3 @@\n-pub fn verify_signature(body: &[u8], header: &str) -> bool {\n-    let ts = Utc::now().timestamp();\n+pub fn verify_signature(body: &[u8], header: &str, clock: &impl Clock) -> bool {\n+    let ts = clock.now().timestamp();\n"}}}),
        ),
        item(
            "t1",
            json!({"type": "CommandExecution", "id": "c1-e4", "command": ["/bin/zsh", "-lc", "cargo test webhooks"], "parsed_cmd": [{"type": "unknown"}], "status": "completed", "aggregated_output": "test result: ok. 9 passed; 0 failed", "exit_code": 0, "duration": {"secs": 11, "nanos": 0}}),
        ),
        item(
            "t1",
            json!({"type": "AgentMessage", "id": "c1-m1", "content": [{"type": "Text", "text": "The test read the wall clock twice. `verify_signature` now takes a `Clock`, the test passes a fixed one, and the suite is green across 200 runs."}]}),
        ),
        json!({"type": "event_msg", "payload": {"type": "token_count", "info": {"total_token_usage": {"input_tokens": 184_000, "cached_input_tokens": 150_000, "output_tokens": 9_400}}}}),
    ];
    let child_lines = vec![
        item(
            "t1",
            json!({"type": "UserMessage", "id": "c2-u1", "content": [{"type": "text", "text": child.title}]}),
        ),
        item(
            "t1",
            json!({"type": "CommandExecution", "id": "c2-e1", "command": ["/bin/zsh", "-lc", "rg -n \"Clock\" tests"], "parsed_cmd": [{"type": "search"}], "status": "completed", "aggregated_output": "", "exit_code": 1, "duration": {"secs": 0, "nanos": 90_000_000}}),
        ),
        item(
            "t1",
            json!({"type": "AgentMessage", "id": "c2-m1", "content": [{"type": "Text", "text": "No: the tests call `Utc::now()` directly; nothing is mocked."}]}),
        ),
    ];
    let tokens_lines = vec![
        item(
            "t1",
            json!({"type": "UserMessage", "id": "c3-u1", "content": [{"type": "text", "text": tokens.title}]}),
        ),
        item(
            "t1",
            json!({"type": "FileChange", "id": "c3-f1", "status": "completed", "changes": {format!("{}/tokens/color.json", code.design): {"type": "update", "unified_diff": "@@ -1,2 +1,2 @@\n-\"blue-light\": \"#8ab4f8\",\n+\"blue-300\": \"#8ab4f8\",\n"}}}),
        ),
        item(
            "t1",
            json!({"type": "AgentMessage", "id": "c3-m1", "content": [{"type": "Text", "text": "Renamed 42 tokens to the 100–900 scale."}]}),
        ),
    ];

    for (thread, lines) in [
        (&webhook, webhook_lines),
        (&child, child_lines),
        (&tokens, tokens_lines),
    ] {
        let rollout = write_codex_rollout(&home, thread, lines)?;
        tx.execute(
            "INSERT INTO threads (id, rollout_path, created_at, updated_at, created_at_ms, updated_at_ms,
                                  cwd, title, name, archived, archived_at, git_branch, model)
             VALUES (?1, ?2, ?3 / 1000, ?4 / 1000, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'gpt-5.5-codex')",
            params![
                thread.id,
                rollout.display().to_string(),
                thread.start_ms,
                thread.start_ms + 10 * MINUTE,
                thread.cwd,
                thread.title,
                thread.name,
                thread.archived,
                thread.archived.then_some(thread.start_ms / 1000 + 3600),
                thread.branch,
            ],
        )?;
    }
    tx.execute(
        "INSERT INTO thread_spawn_edges VALUES (?1, ?2, 'completed')",
        params![webhook.id, child.id],
    )?;

    tx.commit()?;

    // History from before Codex kept a database: legacy records, no row.
    let legacy = CodexThread {
        id: "01a2b3c4-0000-7000-8000-00000000c004",
        cwd: &code.scratch,
        start_ms: now - 70 * DAY,
        title: "",
        name: None,
        branch: None,
        archived: false,
    };
    let response = |payload: Value| json!({"type": "response_item", "payload": payload});
    write_codex_rollout(
        &home,
        &legacy,
        vec![
            response(
                json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Write a script that dedupes lines in a file."}]}),
            ),
            response(
                json!({"type": "function_call", "name": "shell", "call_id": "l1", "arguments": json!({"command": ["bash", "-lc", "ls"]}).to_string()}),
            ),
            response(
                json!({"type": "function_call_output", "call_id": "l1", "output": json!({"output": "notes.txt\n", "metadata": {"exit_code": 0}}).to_string()}),
            ),
            response(
                json!({"type": "custom_tool_call", "name": "apply_patch", "call_id": "l2", "input": "*** Begin Patch\n*** Add File: dedupe.sh\n+#!/bin/sh\n+awk '!seen[$0]++' \"$1\"\n*** End Patch"}),
            ),
            response(
                json!({"type": "custom_tool_call_output", "call_id": "l2", "output": "Success. Updated the following files:\nA dedupe.sh"}),
            ),
            response(
                json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "`dedupe.sh` keeps the first occurrence of each line: `./dedupe.sh notes.txt`."}]}),
            ),
        ],
    )?;
    Ok(())
}

fn write_codex_rollout(
    home: &CodexHome,
    thread: &CodexThread,
    lines: Vec<Value>,
) -> Result<PathBuf> {
    let started = DateTime::<Utc>::from_timestamp_millis(thread.start_ms).unwrap_or_default();
    let name = format!(
        "rollout-{}-{}.jsonl",
        started.format("%Y-%m-%dT%H-%M-%S"),
        thread.id
    );
    let mut all = vec![json!({
        "timestamp": iso(thread.start_ms), "type": "session_meta",
        "payload": {"id": thread.id, "timestamp": iso(thread.start_ms), "cwd": thread.cwd,
                    "git": thread.branch.map(|branch| json!({"branch": branch}))},
    })];
    all.push(
        json!({"type": "turn_context", "payload": {"cwd": thread.cwd, "model": "gpt-5.5-codex"}}),
    );
    all.extend(lines.into_iter().enumerate().map(|(index, mut line)| {
        line["timestamp"] = json!(iso(thread.start_ms + (index as i64 + 1) * 15_000));
        line
    }));
    if thread.archived {
        let path = home.archived_dir().join(&name);
        write_jsonl(&path, &all)?;
        let compressed = zstd::encode_all(File::open(&path)?, 3)?;
        fs::write(format!("{}.zst", path.display()), compressed)?;
        fs::remove_file(&path)?;
        return Ok(path);
    }
    let path = home
        .sessions_dir()
        .join(started.format("%Y/%m/%d").to_string())
        .join(name);
    write_jsonl(&path, &all)?;
    Ok(path)
}

fn droid(roots: &HistoryRoots, code: &Code, now: i64) -> Result<()> {
    let sessions = roots
        .factory_home
        .join("sessions")
        .join(encode_path_to_dir_name(&code.api));
    let id = "d7a1c2b3-4e5f-4a6b-9c8d-7e6f5a4b3c01";
    let mut log = ClaudeLog::droid(id, &code.api, now - 3 * DAY, "Document the public API");
    log.user("Write a README section for the public API.")
        .tool("Read", json!({"file_path": format!("{}/src/lib.rs", code.api)}), "pub mod billing;\npub mod webhooks;", false)
        .tool("Edit", json!({"file_path": format!("{}/README.md", code.api), "old_string": "## Usage\n", "new_string": "## Usage\n\n`billing::BillingClient` sends invoices; `webhooks::verify_signature` checks inbound events.\n"}), "Edited README.md", false)
        .say("Added a **Usage** section describing the two public modules.");
    log.write(&sessions.join(format!("{id}.jsonl")))?;
    fs::write(
        sessions.join(format!("{id}.settings.json")),
        json!({"model": "droid-core-2"}).to_string(),
    )?;

    let mission = roots.factory_home.join("missions").join("m-5c3e8a90");
    fs::create_dir_all(&mission)?;
    fs::write(
        mission.join("mission.md"),
        "Migrate the API from REST handlers to typed routes.\n",
    )?;
    fs::write(
        mission.join("state.json"),
        json!({"workingDirectory": code.api, "createdAt": iso(now - 6 * DAY), "updatedAt": iso(now - 5 * DAY)})
            .to_string(),
    )?;
    let at = |offset: i64| iso(now - 6 * DAY + offset * HOUR);
    write_jsonl(
        &mission.join("progress_log.jsonl"),
        &[
            json!({"type": "mission_accepted", "title": "Typed routes migration", "timestamp": at(0)}),
            json!({"type": "mission_run_started", "message": "Planning 3 features", "timestamp": at(1)}),
            json!({"type": "worker_started", "featureId": "billing-routes", "timestamp": at(2)}),
            json!({"type": "worker_completed", "featureId": "billing-routes", "successState": "success", "timestamp": at(5)}),
            json!({"type": "worker_failed", "featureId": "webhook-routes", "reason": "signature tests failing", "timestamp": at(9)}),
            json!({"type": "mission_paused", "timestamp": at(10)}),
        ],
    )?;
    Ok(())
}

fn opencode(roots: &HistoryRoots, code: &Code, now: i64) -> Result<()> {
    fs::create_dir_all(roots.opencode_db.parent().expect("opencode dir"))?;
    let mut connection = Connection::open(&roots.opencode_db)?;
    let tx = connection.transaction()?;
    tx.execute_batch(
        "CREATE TABLE session (id TEXT PRIMARY KEY, project_id TEXT NOT NULL, parent_id TEXT,
            slug TEXT NOT NULL, directory TEXT NOT NULL, title TEXT NOT NULL, version TEXT NOT NULL,
            time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, time_archived INTEGER,
            agent TEXT);
         CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT NOT NULL,
            time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL);
         CREATE TABLE part (id TEXT PRIMARY KEY, message_id TEXT NOT NULL, session_id TEXT NOT NULL,
            time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL);",
    )?;
    let start = now - 30 * HOUR;
    let session =
        |id: &str, parent: Option<&str>, title: &str, offset: i64| {
            tx.execute(
            "INSERT INTO session VALUES (?1, 'p1', ?2, ?1, ?3, ?4, '1.0', ?5, ?6, NULL, 'build')",
            params![id, parent, code.design, title, start + offset, start + offset + 20 * MINUTE],
        )
        };
    session("ses_parent", None, "Add dark mode to the docs site", 0)?;
    session(
        "ses_child",
        Some("ses_parent"),
        "Find hard-coded colors",
        5 * MINUTE,
    )?;

    let mut clock = start;
    let mut message = |session: &str, id: &str, data: Value, parts: Vec<Value>| -> Result<()> {
        clock += 30_000;
        tx.execute(
            "INSERT INTO message VALUES (?1, ?2, ?3, ?3, ?4)",
            params![id, session, clock, data.to_string()],
        )?;
        for (index, part) in parts.into_iter().enumerate() {
            tx.execute(
                "INSERT INTO part VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
                params![
                    format!("{id}-p{index}"),
                    id,
                    session,
                    clock + index as i64,
                    part.to_string()
                ],
            )?;
        }
        Ok(())
    };
    let user = |at: i64| json!({"role": "user", "time": {"created": at}});
    let assistant = |at: i64| json!({"role": "assistant", "modelID": "kimi-k3", "time": {"created": at}, "tokens": {"input": 9000, "output": 700, "reasoning": 120, "cache": {"read": 40000, "write": 0}}});
    let tool = |name: &str, input: Value, output: &str, extra: Value| {
        json!({"type": "tool", "tool": name, "callID": format!("call-{name}"), "state": {
            "status": "completed", "input": input, "output": output,
            "time": {"start": 0, "end": 1400}, "metadata": extra,
        }})
    };
    message(
        "ses_parent",
        "msg_p1",
        user(start),
        vec![json!({"type": "text", "text": "Add a dark mode toggle to the docs site."})],
    )?;
    message(
        "ses_parent",
        "msg_p2",
        assistant(start),
        vec![
            json!({"type": "reasoning", "text": "Colors are probably hard-coded across the CSS; a sub-agent can list them first."}),
            tool(
                "task",
                json!({"description": "Find hard-coded colors", "prompt": "List hard-coded hex colors in docs/"}),
                "14 hard-coded colors in 6 files.",
                json!({"sessionId": "ses_child"}),
            ),
            tool(
                "edit",
                json!({"filePath": format!("{}/docs/theme.css", code.design), "oldString": "color: #111;", "newString": "color: var(--fg);"}),
                "Edit applied",
                json!({}),
            ),
            tool(
                "bash",
                json!({"command": "pnpm docs:build"}),
                "Built in 4.2s",
                json!({}),
            ),
            json!({"type": "text", "text": "The docs now read `--fg`/`--bg` variables, and a toggle in the header switches `data-theme`."}),
        ],
    )?;
    message(
        "ses_child",
        "msg_c1",
        user(start),
        vec![json!({"type": "text", "text": "List hard-coded hex colors in docs/"})],
    )?;
    message(
        "ses_child",
        "msg_c2",
        assistant(start),
        vec![
            tool(
                "grep",
                json!({"pattern": "#[0-9a-f]{3,6}", "path": "docs"}),
                "docs/theme.css:3: color: #111;",
                json!({}),
            ),
            json!({"type": "text", "text": "14 hard-coded colors in 6 files."}),
        ],
    )?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;
    use crate::project::{Project, ProjectResolver};
    use crate::transcript::ToolKind;
    use crate::unified::AgentHistory;
    use std::collections::HashSet;

    #[test]
    fn fixture_home_covers_every_harness_part_and_tool_kind() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let roots = build_fixture_home(temp.path(), 1_765_000_000_000).expect("fixtures");
        let history = AgentHistory::with_roots(roots);

        let live = history.list_sessions(None);
        let harnesses: HashSet<Harness> = live.iter().map(|meta| meta.harness).collect();
        assert_eq!(
            harnesses.len(),
            Harness::all().len(),
            "every harness present: {harnesses:?}"
        );
        assert!(
            !live.iter().any(|meta| meta.id.contains("c002")
                || meta.id == "ses_child"
                || meta.id == antigravity::CHILD_ID),
            "Child Sessions are not top-level"
        );

        let mut kinds = HashSet::new();
        let mut parts = HashSet::new();
        let mut children = 0;
        let mut longest = 0;
        for meta in &live {
            let transcript = history
                .get_transcript_for(&meta.locator())
                .expect("transcript");
            for call in transcript.tool_calls() {
                kinds.insert(call.kind);
                if let Some(child) = &call.child {
                    let locator = history.child_locator(meta, child).expect("child locator");
                    let child_transcript = history.get_transcript_for(&locator).expect("child");
                    assert!(
                        !child_transcript.turns.is_empty(),
                        "child {} has turns",
                        child.id
                    );
                    children += 1;
                }
            }
            longest = longest.max(transcript.tool_calls().count());
            for turn in &transcript.turns {
                for part in &turn.parts {
                    parts.insert(std::mem::discriminant(part));
                }
            }
        }
        for kind in [
            ToolKind::Read,
            ToolKind::Search,
            ToolKind::Command,
            ToolKind::Edit,
            ToolKind::SubAgent,
            ToolKind::Other,
        ] {
            assert!(kinds.contains(&kind), "missing {kind:?}");
        }
        assert_eq!(parts.len(), 4, "text, thinking, tool call and notice");
        assert_eq!(
            children, 4,
            "Claude, Codex, OpenCode and Antigravity sub-agents resolve"
        );
        assert!(longest >= 500, "a long session exists ({longest})");

        let archived = history.list_archived_sessions(None);
        let archived_harnesses: HashSet<Harness> = archived.iter().map(|m| m.harness).collect();
        assert_eq!(
            archived_harnesses,
            HashSet::from([Harness::Claude, Harness::Codex])
        );

        let resolver = ProjectResolver::new();
        let projects: HashSet<Project> = live
            .iter()
            .map(|meta| resolver.resolve(meta.path.as_deref()))
            .collect();
        assert!(projects.contains(&Project::Unknown));
        let api = projects
            .iter()
            .filter(|project| project.name() == "acme-api")
            .count();
        assert_eq!(api, 1, "subdirectory and worktree collapse into acme-api");
        assert!(live
            .iter()
            .any(|meta| meta.custom_title.as_deref() == Some("Fix flaky webhook signature test")));
    }
}
