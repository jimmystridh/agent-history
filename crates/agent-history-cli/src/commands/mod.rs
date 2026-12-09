use agent_history_lib::{AgentHistory, ConversationMeta};
use anyhow::Result;

pub mod archive;
pub mod duplicate;
pub mod list;
pub mod rename;
pub mod repath;
pub mod search;
pub mod show;
pub mod transfer;
pub mod unarchive;

fn load_claude_meta(
    history: &AgentHistory,
    id: &str,
    include_archived: bool,
) -> Result<ConversationMeta> {
    let meta = history
        .find_claude_by_id(id, include_archived)
        .ok_or_else(|| anyhow::anyhow!("Claude Code session not found: {}", id))?;
    Ok(history.get_meta_and_transcript(&meta.locator())?.0)
}

fn archived_claude_meta(history: &AgentHistory, id: &str) -> Result<ConversationMeta> {
    history
        .find_archived_by_id(id)
        .ok_or_else(|| anyhow::anyhow!("Archived session not found: {}", id))
}
