use agent_history_lib::{AgentHistory, ConversationMeta, MutationOutcome, SessionPreview};
use anyhow::Result;

use crate::models::ActionOutput;

pub mod archive;
pub mod duplicate;
pub mod export;
pub mod label;
pub mod list;
pub mod rename;
pub mod repath;
pub mod resume;
pub mod search;
pub mod semantic;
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

/// The name a session list shows for a Session, as the desktop app picks it.
fn title_of(meta: &ConversationMeta, preview: &SessionPreview) -> String {
    [
        meta.custom_title.as_deref(),
        preview.title.as_deref(),
        meta.title(),
        preview.first_prompt.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter_map(|title| title.lines().map(str::trim).find(|line| !line.is_empty()))
    .next()
    .map_or_else(
        || "Untitled session".to_string(),
        |title| title.chars().take(120).collect(),
    )
}

fn session_title(history: &AgentHistory, meta: &ConversationMeta) -> String {
    title_of(meta, &history.preview(meta))
}

fn action_output(action: &str, meta: &ConversationMeta, outcome: MutationOutcome) -> ActionOutput {
    ActionOutput {
        action: action.into(),
        id: outcome.id,
        original_path: meta.file.display().to_string(),
        new_path: outcome.file.display().to_string(),
    }
}
