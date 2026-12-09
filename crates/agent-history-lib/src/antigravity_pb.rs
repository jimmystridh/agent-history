//! The parts of Antigravity's protobuf messages that a Transcript needs.
//!
//! Field numbers follow the `exa.cortex_pb` / `exa.jetski_cortex_pb`
//! descriptors embedded in the `agy` binary. Fields the reader never shows
//! are left out; prost skips them on decode.

use prost::Message;

pub(crate) mod step_type {
    pub const USER_INPUT: i32 = 14;
    pub const PLANNER_RESPONSE: i32 = 15;
    pub const ERROR_MESSAGE: i32 = 17;
    pub const SYSTEM_MESSAGE: i32 = 101;
    /// Bookkeeping steps that never show in a Transcript.
    pub const HIDDEN: [i32; 6] = [
        2,   // FINISH
        23,  // CHECKPOINT
        98,  // CONVERSATION_HISTORY
        99,  // KNOWLEDGE_ARTIFACTS
        139, // DIRECTORY_RULES
        141, // CONFIG
    ];
}

pub(crate) mod step_status {
    pub const DONE: i32 = 3;
    pub const INVALID: i32 = 4;
    pub const CANCELED: i32 = 6;
    pub const ERROR: i32 = 7;
    pub const INTERRUPTED: i32 = 12;
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct Timestamp {
    #[prost(int64, tag = "1")]
    pub seconds: i64,
    #[prost(int32, tag = "2")]
    pub nanos: i32,
}

impl Timestamp {
    #[cfg(any(test, feature = "fixtures"))]
    pub fn from_ms(ms: i64) -> Self {
        Self {
            seconds: ms.div_euclid(1000),
            nanos: (ms.rem_euclid(1000) * 1_000_000) as i32,
        }
    }

    pub fn as_ms(&self) -> Option<i64> {
        (self.seconds > 0).then(|| self.seconds * 1000 + i64::from(self.nanos) / 1_000_000)
    }
}

/// `gemini_coder.Step`: one row of a conversation's `steps` table.
#[derive(Clone, PartialEq, Message)]
pub(crate) struct Step {
    #[prost(int32, tag = "1")]
    pub r#type: i32,
    #[prost(int32, tag = "4")]
    pub status: i32,
    #[prost(message, optional, tag = "5")]
    pub metadata: Option<StepMetadata>,
    #[prost(message, optional, tag = "10")]
    pub code_action: Option<CodeAction>,
    #[prost(message, optional, tag = "14")]
    pub view_file: Option<ViewFile>,
    #[prost(message, optional, tag = "15")]
    pub list_directory: Option<ListDirectory>,
    #[prost(message, optional, tag = "19")]
    pub user_input: Option<UserInput>,
    #[prost(message, optional, tag = "20")]
    pub planner_response: Option<PlannerResponse>,
    #[prost(message, optional, tag = "24")]
    pub error_message: Option<ErrorMessage>,
    #[prost(message, optional, tag = "28")]
    pub run_command: Option<RunCommand>,
    #[prost(message, optional, tag = "31")]
    pub error: Option<ErrorDetails>,
    #[prost(message, optional, tag = "42")]
    pub search_web: Option<SearchWeb>,
    #[prost(message, optional, tag = "114")]
    pub system_message: Option<SystemMessage>,
    #[prost(message, optional, tag = "140")]
    pub generic: Option<Generic>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct StepMetadata {
    #[prost(message, optional, tag = "1")]
    pub created_at: Option<Timestamp>,
    #[prost(message, optional, tag = "4")]
    pub tool_call: Option<ToolCall>,
    #[prost(message, optional, tag = "8")]
    pub completed_at: Option<Timestamp>,
    #[prost(message, optional, tag = "9")]
    pub model_usage: Option<ModelUsage>,
    #[prost(message, optional, tag = "32")]
    pub started_at: Option<Timestamp>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct ToolCall {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(string, tag = "2")]
    pub name: String,
    #[prost(string, tag = "3")]
    pub arguments_json: String,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct ModelUsage {
    #[prost(uint64, tag = "2")]
    pub input_tokens: u64,
    #[prost(uint64, tag = "3")]
    pub output_tokens: u64,
    #[prost(uint64, tag = "4")]
    pub cache_write_tokens: u64,
    #[prost(uint64, tag = "5")]
    pub cache_read_tokens: u64,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct UserInput {
    #[prost(string, tag = "1")]
    pub query: String,
    #[prost(string, tag = "2")]
    pub user_response: String,
    #[prost(message, repeated, tag = "3")]
    pub items: Vec<TextOrScopeItem>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct TextOrScopeItem {
    #[prost(string, tag = "1")]
    pub text: String,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct PlannerResponse {
    #[prost(string, tag = "1")]
    pub response: String,
    #[prost(string, tag = "3")]
    pub thinking: String,
    #[prost(string, tag = "8")]
    pub modified_response: String,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct Generic {
    #[prost(message, optional, tag = "2")]
    pub result: Option<GenericResult>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct GenericResult {
    #[prost(string, tag = "1")]
    pub result: String,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct RunCommand {
    #[prost(string, tag = "4")]
    pub stdout: String,
    #[prost(string, tag = "5")]
    pub stderr: String,
    #[prost(int32, optional, tag = "6")]
    pub exit_code: Option<i32>,
    #[prost(message, optional, tag = "21")]
    pub combined_output: Option<RunCommandOutput>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct RunCommandOutput {
    #[prost(string, tag = "1")]
    pub full: String,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct SearchWeb {
    #[prost(string, tag = "5")]
    pub summary: String,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct ViewFile {
    #[prost(string, tag = "4")]
    pub content: String,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct ListDirectory {
    #[prost(string, repeated, tag = "2")]
    pub children: Vec<String>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct CodeAction {
    #[prost(string, tag = "26")]
    pub description: String,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct SystemMessage {
    #[prost(string, tag = "1")]
    pub message: String,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct ErrorMessage {
    #[prost(message, optional, tag = "3")]
    pub error: Option<ErrorDetails>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct ErrorDetails {
    #[prost(string, tag = "1")]
    pub user_error_message: String,
    #[prost(string, tag = "2")]
    pub short_error: String,
}

/// `exa.cortex_pb.CortexTrajectoryMetadata`, the conversation's
/// `trajectory_metadata_blob`.
#[derive(Clone, PartialEq, Message)]
pub(crate) struct TrajectoryMetadata {
    #[prost(message, repeated, tag = "1")]
    pub workspaces: Vec<Workspace>,
    #[prost(message, optional, tag = "2")]
    pub created_at: Option<Timestamp>,
    #[prost(string, tag = "5")]
    pub parent_conversation_id: String,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct Workspace {
    #[prost(string, tag = "1")]
    pub folder_uri: String,
    #[prost(string, tag = "4")]
    pub branch_name: String,
}

/// `exa.jetski_cortex_pb.CascadeTrajectorySummary`, the `raw_summary` column
/// of `conversation_summaries.db`.
#[derive(Clone, PartialEq, Message)]
pub(crate) struct TrajectorySummary {
    #[prost(string, tag = "1")]
    pub summary: String,
    #[prost(message, optional, tag = "3")]
    pub last_modified_time: Option<Timestamp>,
    #[prost(message, optional, tag = "7")]
    pub created_time: Option<Timestamp>,
    #[prost(message, repeated, tag = "9")]
    pub workspaces: Vec<Workspace>,
}
