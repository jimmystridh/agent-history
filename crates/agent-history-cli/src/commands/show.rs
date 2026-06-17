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
            // Fall back to the Claude archive if not found.
            if filter.is_none() || filter == Some(Harness::Claude) {
                history.claude_archive_file(&args.id).and_then(|_| {
                    let archive_dir =
                        agent_history_lib::archive_root_dir(history.claude_projects_dir());
                    let reader = agent_history_lib::ChatReader::with_projects_dir(archive_dir);
                    reader
                        .list_conversations()
                        .ok()?
                        .into_iter()
                        .find(|c| c.id == args.id)
                })
            } else {
                None
            }
        })
        .ok_or_else(|| anyhow::anyhow!("Session not found: {}", args.id))?;

    let (_, messages) =
        history.get_meta_and_messages(meta.harness, meta.is_mission, &meta.id, &meta.file)?;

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
