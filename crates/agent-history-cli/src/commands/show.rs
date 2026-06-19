use agent_history_lib::{AgentHistory, Harness};
use anyhow::Result;
use clap::Args;

use crate::models::{ConversationOutput, MessageItem};

#[derive(Debug, Args)]
pub struct ShowArgs {
    /// Session ID to show
    pub id: String,
}

pub fn execute(
    history: &AgentHistory,
    filter: Option<Harness>,
    args: &ShowArgs,
) -> Result<ConversationOutput> {
    // Search across all harnesses (respecting the filter) for the requested id.
    let meta = history
        .list_sessions(filter)
        .into_iter()
        .find(|m| m.id == args.id)
        .or_else(|| {
            if filter.is_none() || filter == Some(Harness::Claude) {
                history
                    .list_archived_sessions(filter)
                    .into_iter()
                    .find(|c| c.id == args.id)
            } else {
                None
            }
        })
        .ok_or_else(|| anyhow::anyhow!("Session not found: {}", args.id))?;

    let (_, messages) = history.get_meta_and_messages(&meta.locator())?;

    Ok(ConversationOutput {
        id: meta.id,
        harness: meta.harness,
        path: meta.path,
        summary: meta.summary,
        messages: messages
            .into_iter()
            .map(|m| MessageItem {
                role: m.role,
                content: m.content,
                model: m.model,
            })
            .collect(),
    })
}
