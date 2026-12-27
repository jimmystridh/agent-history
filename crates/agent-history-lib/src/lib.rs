//! agent-history-lib - Library for reading agent coding session history.
//!
//! Supports Claude Code (`~/.claude`), OpenAI Codex CLI (`~/.codex`),
//! Factory Droid (`~/.factory`), OpenCode (`~/.local/share/opencode`) and
//! Google Antigravity (`~/.gemini`).
//!
//! # Example
//!
//! ```no_run
//! use agent_history_lib::{AgentHistory, Harness};
//!
//! let history = AgentHistory::new();
//! let sessions = history.list_sessions(None);
//!
//! for session in &sessions {
//!     println!("[{}] {}: {:?}", session.harness, session.id, session.summary);
//! }
//! ```

mod antigravity_annotations;
mod antigravity_pb;
mod claude_parse;
mod codex_parse;
mod formatting;
mod head_cache;
mod injected;

pub mod antigravity;
pub mod antigravity_write;
pub mod claude_desktop;
pub mod codex;
pub mod codex_store;
pub mod codex_write;
pub mod error;
pub mod export;
pub mod factory;
#[cfg(any(test, feature = "fixtures"))]
pub mod fixtures;
pub mod harness;
pub mod index;
mod json_store;
pub mod labels;
pub mod opencode;
pub mod operations;
pub mod paths;
pub mod preview;
pub mod pricing;
pub mod project;
pub mod reader;
mod replace;
pub mod resume;
pub mod search;
pub mod semantic;
pub mod session;
pub mod settings;
pub mod stars;
pub mod tail;
pub mod terminal;
pub mod tool_output;
pub mod transcript;
pub mod transfer;
pub mod unified;
pub mod writer;

pub use antigravity::AntigravityReader;
pub use antigravity_write::AntigravityWriter;
pub use claude_desktop::{open_in_claude_desktop, resume_link, ClaudeDesktop};
pub use codex::CodexReader;
pub use codex_store::CodexHome;
pub use codex_write::{CodexChange, CodexWriter};
pub use error::{HistoryError, Result};
pub use export::{export_html, render_html};
pub use factory::FactoryReader;
pub use harness::Harness;
pub use index::{
    index_path_for_session, update_custom_title, SessionIndex, SessionIndexCache, SessionIndexEntry,
};
pub use labels::{label_name, Label, LabelBook, LabelColor, Labels, LABELS_FILE};
pub use opencode::OpenCodeReader;
pub use operations::{Blocker, MutationOutcome, SessionOperation};
pub use paths::{
    archive_root_dir, compute_relative_path, config_dir, data_dir, encode_path_to_dir_name,
};
pub use preview::SessionPreview;
pub use pricing::{
    CostEstimate, CurrencyConversion, LongContextPricing, ModelPricing, PricingBook, PricingTable,
};
pub use project::{Project, ProjectResolver};
pub use reader::{short_path, sort_conversations_by_earliest, ChatReader, ConversationMeta};
pub use resume::ResumeCommand;
pub use search::{
    looks_like_session_id, FoundBy, IndexProgress, SearchHit, SearchIndex, SyncStats,
};
pub use semantic::{SemanticSearch, SemanticStatus};
pub use session::{SessionKind, SessionLocator, SessionScope};
pub use settings::Settings;
pub use stars::{Stars, STARS_FILE};
pub use tail::{TailChange, TranscriptTail};
pub use terminal::Terminal;
pub use transcript::{
    ChildRef, EditChange, FileEdit, Part, Role, TokenUsage, ToolCall, ToolKind, ToolStatus,
    Transcript, Turn, UsageRecord,
};
pub use transfer::{
    copy_session, transfer_session, transfer_session_with_roots, Destination, TransferResult,
    TransferRoots,
};
pub use unified::{AgentHistory, HistoryRoots};
pub use writer::{
    archive_session, duplicate_session, generate_uuid, rename_session, repath_session,
    unarchive_session, SessionAction,
};
