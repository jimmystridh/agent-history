use agent_history_lib::{AgentHistory, ConversationMeta, MutationOutcome};
use anyhow::Result;

use crate::models::ActionOutput;

pub mod archive;
pub mod duplicate;
pub mod label;
pub mod list;
pub mod rename;
pub mod repath;
pub mod search;
pub mod show;
pub mod star;
pub mod transfer;
pub mod unarchive;

/// A live or archived Session by id, from any Harness.
fn find_session(history: &AgentHistory, id: &str) -> Result<ConversationMeta> {
    history
        .find_by_id(id)
        .or_else(|| history.find_archived_by_id(id))
        .ok_or_else(|| anyhow::anyhow!("Session not found: {}", id))
}

fn action_output(action: &str, meta: &ConversationMeta, outcome: MutationOutcome) -> ActionOutput {
    ActionOutput {
        action: action.into(),
        id: outcome.id,
        original_path: meta.file.display().to_string(),
        new_path: outcome.file.display().to_string(),
    }
}
