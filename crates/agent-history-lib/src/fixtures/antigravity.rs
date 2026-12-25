//! Antigravity conversations in the IDE's and CLI's on-disk format: a SQLite
//! file of protobuf steps per conversation, titled by the CLI's summaries
//! database.

use prost::Message;
use rusqlite::{params, Connection};
use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use crate::antigravity_pb::{
    step_status, step_type, CodeAction, ErrorDetails, Generic, GenericResult, ModelUsage,
    PlannerResponse, RunCommand, RunCommandOutput, Step, StepMetadata, TextOrScopeItem, Timestamp,
    ToolCall, TrajectoryMetadata, TrajectorySummary, UserInput, Workspace,
};
use crate::error::Result;

pub const PARENT_ID: &str = "6f1c2a7e-3d41-4b8e-9a52-0c7d1e2f3a4b";
pub const CHILD_ID: &str = "9e8d7c6b-5a49-4382-a716-152433445566";

const RUN_COMMAND: i32 = 21;
const GENERIC: i32 = 132;
const CHECKPOINT: i32 = 23;

/// One conversation to write below `<home>/.gemini/antigravity-cli`.
pub struct Conversation {
    id: String,
    parent: String,
    title: Option<String>,
    workspace: String,
    branch: String,
    start_ms: i64,
    script: Script,
}

enum Script {
    FlakyRetry,
    Research,
}

impl Conversation {
    pub fn parent() -> Self {
        Self {
            id: PARENT_ID.into(),
            parent: String::new(),
            title: Some("Fix flaky retry test".into()),
            workspace: "/work/acme api".into(),
            branch: "fix/retry".into(),
            start_ms: 1_790_000_000_000,
            script: Script::FlakyRetry,
        }
    }

    pub fn child(parent: &str) -> Self {
        Self {
            id: CHILD_ID.into(),
            parent: parent.into(),
            title: Some("Research retry backoff".into()),
            script: Script::Research,
            ..Self::parent()
        }
    }

    /// Absent from the summaries database, as the IDE's own conversations are.
    pub fn unsummarized(self) -> Self {
        Self {
            title: None,
            ..self
        }
    }

    pub fn in_workspace(self, workspace: &str, start_ms: i64) -> Self {
        Self {
            workspace: workspace.into(),
            start_ms,
            ..self
        }
    }
}

/// Writes `spec` and returns its id.
pub fn conversation(home: &Path, spec: Conversation) -> Result<String> {
    let app = home.join(".gemini").join("antigravity-cli");
    let dir = app.join("conversations");
    fs::create_dir_all(&dir)?;
    let steps = match spec.script {
        Script::FlakyRetry => flaky_retry(&spec),
        Script::Research => research(&spec),
    };
    let last_ms = spec.start_ms + steps.len() as i64 * 4_000;
    let file = dir.join(format!("{}.db", spec.id));
    write_conversation(&file, &spec, &steps)?;
    // Written at its last step, as an idle conversation's file would be.
    fs::File::options()
        .write(true)
        .open(&file)?
        .set_modified(UNIX_EPOCH + Duration::from_millis(last_ms as u64))?;
    if let Some(title) = &spec.title {
        write_summary(
            &app.join("conversation_summaries.db"),
            &spec,
            title,
            last_ms,
        )?;
    }
    Ok(spec.id)
}

fn workspace(spec: &Conversation) -> Workspace {
    Workspace {
        folder_uri: format!("file://{}", spec.workspace.replace(' ', "%20")),
        branch_name: spec.branch.clone(),
    }
}

fn write_conversation(file: &Path, spec: &Conversation, steps: &[Step]) -> Result<()> {
    let mut connection = Connection::open(file)?;
    let tx = connection.transaction()?;
    tx.execute_batch(
        "CREATE TABLE trajectory_metadata_blob (id text DEFAULT 'main', data blob, PRIMARY KEY (id));
         CREATE TABLE steps (idx integer, step_type integer NOT NULL DEFAULT 0,
             status integer NOT NULL DEFAULT 0, has_subtrajectory numeric NOT NULL DEFAULT false,
             metadata blob, step_payload blob, step_format integer NOT NULL DEFAULT 0,
             PRIMARY KEY (idx));",
    )?;
    let metadata = TrajectoryMetadata {
        workspaces: vec![workspace(spec)],
        created_at: Some(Timestamp::from_ms(spec.start_ms)),
        parent_conversation_id: spec.parent.clone(),
    };
    tx.execute(
        "INSERT INTO trajectory_metadata_blob (data) VALUES (?1)",
        [metadata.encode_to_vec()],
    )?;
    for (index, step) in steps.iter().enumerate() {
        tx.execute(
            "INSERT INTO steps (idx, step_type, status, step_payload) VALUES (?1, ?2, ?3, ?4)",
            params![index as i64, step.r#type, step.status, step.encode_to_vec()],
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn write_summary(db: &Path, spec: &Conversation, title: &str, last_ms: i64) -> Result<()> {
    let mut connection = Connection::open(db)?;
    let tx = connection.transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS conversation_summaries (conversation_id text,
             title text NOT NULL DEFAULT '', preview text NOT NULL DEFAULT '',
             step_count integer NOT NULL DEFAULT 0, last_modified_time datetime NOT NULL,
             workspace_uris text NOT NULL, parent_conversation_id text NOT NULL DEFAULT '',
             raw_summary blob, PRIMARY KEY (conversation_id));",
    )?;
    let raw = TrajectorySummary {
        summary: title.into(),
        last_modified_time: Some(Timestamp::from_ms(last_ms)),
        created_time: Some(Timestamp::from_ms(spec.start_ms)),
        workspaces: vec![workspace(spec)],
    };
    tx.execute(
        "INSERT OR REPLACE INTO conversation_summaries
             (conversation_id, title, preview, last_modified_time, workspace_uris,
              parent_conversation_id, raw_summary)
         VALUES (?1, ?2, ?2, '', ?3, ?4, ?5)",
        params![
            spec.id,
            title,
            format!("[\"{}\"]", workspace(spec).folder_uri),
            spec.parent,
            raw.encode_to_vec()
        ],
    )?;
    tx.commit()?;
    Ok(())
}

struct Steps {
    start_ms: i64,
    steps: Vec<Step>,
}

impl Steps {
    fn new(start_ms: i64) -> Self {
        Self {
            start_ms,
            steps: Vec::new(),
        }
    }

    fn at(&self) -> i64 {
        self.start_ms + self.steps.len() as i64 * 4_000
    }

    fn push(&mut self, r#type: i32, metadata: StepMetadata, fill: impl FnOnce(&mut Step)) {
        let created = self.at();
        let mut step = Step {
            r#type,
            status: step_status::DONE,
            metadata: Some(StepMetadata {
                created_at: Some(Timestamp::from_ms(created)),
                ..metadata
            }),
            ..Step::default()
        };
        fill(&mut step);
        self.steps.push(step);
    }

    fn user(&mut self, text: &str) {
        self.push(step_type::USER_INPUT, StepMetadata::default(), |step| {
            step.user_input = Some(UserInput {
                user_response: text.into(),
                items: vec![TextOrScopeItem { text: text.into() }],
                ..UserInput::default()
            });
        });
    }

    fn reply(&mut self, thinking: &str, response: &str) {
        let usage = ModelUsage {
            input_tokens: 2_400,
            output_tokens: 60,
            cache_read_tokens: 1_800,
            ..ModelUsage::default()
        };
        let metadata = StepMetadata {
            model_usage: Some(usage),
            ..StepMetadata::default()
        };
        self.push(step_type::PLANNER_RESPONSE, metadata, |step| {
            step.planner_response = Some(PlannerResponse {
                thinking: thinking.into(),
                response: response.into(),
                ..PlannerResponse::default()
            });
        });
    }

    fn tool(
        &mut self,
        name: &str,
        args: serde_json::Value,
        r#type: i32,
        fill: impl FnOnce(&mut Step),
    ) {
        let id = format!("call_{}", self.steps.len());
        let started = self.at();
        let metadata = StepMetadata {
            tool_call: Some(ToolCall {
                id,
                name: name.into(),
                arguments_json: args.to_string(),
            }),
            started_at: Some(Timestamp::from_ms(started)),
            completed_at: Some(Timestamp::from_ms(started + 2_000)),
            ..StepMetadata::default()
        };
        self.push(r#type, metadata, fill);
    }

    fn generic(&mut self, name: &str, args: serde_json::Value, result: &str) {
        let result = format!(
            "Created At: 2026-12-01T10:00:00Z\nCompleted At: 2026-12-01T10:00:02Z\n{result}"
        );
        self.tool(name, args, GENERIC, |step| {
            step.generic = Some(Generic {
                result: Some(GenericResult { result }),
            });
        });
    }
}

fn flaky_retry(spec: &Conversation) -> Vec<Step> {
    let file = format!("{}/tests/retry.rs", spec.workspace);
    let mut steps = Steps::new(spec.start_ms);
    steps.user("The retry test fails one run in five, find out why");
    steps.reply(
        "A one-in-five failure smells like a timing assumption in the test.",
        "I'll read the test and run it a few times.",
    );
    steps.generic(
        "view_file",
        serde_json::json!({ "AbsolutePath": file, "toolSummary": "Read retry test" }),
        "1: #[test]\n2: fn retry() {\n3:     sleep(10);\n4: }",
    );
    steps.tool(
        "run_command",
        serde_json::json!({ "CommandLine": "cargo test retry", "Cwd": spec.workspace, "toolSummary": "Run the retry test" }),
        RUN_COMMAND,
        |step| {
            step.run_command = Some(RunCommand {
                exit_code: Some(101),
                combined_output: Some(RunCommandOutput {
                    full: "test retry ... FAILED".into(),
                }),
                ..RunCommand::default()
            });
        },
    );
    steps.generic(
        "edit_file",
        serde_json::json!({ "Path": file, "Target": "sleep(10)", "Replacement": "sleep(backoff)" }),
        "Made 1 replacement (+1/-1 lines).",
    );
    steps.generic(
        "invoke_subagent",
        serde_json::json!({ "TypeName": "research", "Prompt": "How do other crates test exponential backoff?" }),
        &format!("Created the following subagents:\n{{\n  \"conversationId\":  \"{CHILD_ID}\"\n}}"),
    );
    steps.push(CHECKPOINT, StepMetadata::default(), |_| {});
    steps.push(step_type::ERROR_MESSAGE, StepMetadata::default(), |step| {
        step.error_message = Some(crate::antigravity_pb::ErrorMessage {
            error: Some(ErrorDetails {
                user_error_message: "Individual quota reached. Resets in 8m.".into(),
                ..ErrorDetails::default()
            }),
        });
    });
    steps.reply(
        "",
        "The test slept a fixed 10 ms before asserting; it now waits for the backoff it configured.",
    );
    steps.steps
}

fn research(spec: &Conversation) -> Vec<Step> {
    let mut steps = Steps::new(spec.start_ms + 20_000);
    steps.push(step_type::SYSTEM_MESSAGE, StepMetadata::default(), |step| {
        step.system_message = Some(crate::antigravity_pb::SystemMessage {
            message: "[Message] timestamp=2026-12-01T10:00:20Z sender=parent content=How do other crates test exponential backoff?".into(),
        });
    });
    steps.generic(
        "search_web",
        serde_json::json!({ "query": "rust test exponential backoff deterministic clock" }),
        "Most crates inject a clock so tests can advance time.",
    );
    steps.tool(
        "write_to_file",
        serde_json::json!({ "TargetFile": format!("{}/notes/backoff.md", spec.workspace), "CodeContent": "Inject a clock.\n" }),
        5,
        |step| {
            step.code_action = Some(CodeAction {
                description: "Write research notes".into(),
            });
        },
    );
    steps.reply(
        "",
        "Inject a clock and advance it in the test instead of sleeping.",
    );
    steps.steps
}
