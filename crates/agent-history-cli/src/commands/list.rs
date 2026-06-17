use agent_history_lib::{AgentHistory, ConversationMeta, Harness, SessionIndexCache};
use anyhow::Result;
use clap::Args;

use crate::models::{ConversationItem, ConversationListOutput};

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Include archived Claude Code conversations
    #[arg(short, long)]
    pub archived: bool,
}

fn enrich(
    conv: &ConversationMeta,
    cache: &mut SessionIndexCache,
    archived: bool,
) -> ConversationItem {
    let index_entry = cache.find_entry_for_session(&conv.file);

    ConversationItem {
        id: conv.id.clone(),
        harness: conv.harness,
        path: conv.path.clone(),
        summary: conv.summary.clone(),
        custom_title: conv
            .custom_title
            .clone()
            .or_else(|| index_entry.as_ref().and_then(|e| e.custom_title.clone())),
        first_prompt: index_entry.as_ref().and_then(|e| e.first_prompt.clone()),
        git_branch: index_entry.as_ref().and_then(|e| e.git_branch.clone()),
        created_at: conv.created_at,
        archived,
        is_mission: conv.is_mission,
    }
}

pub fn execute(
    history: &AgentHistory,
    filter: Option<Harness>,
    args: &ListArgs,
) -> Result<ConversationListOutput> {
    let mut cache = SessionIndexCache::new();

    let mut conversations: Vec<ConversationItem> = history
        .list_sessions(filter)
        .iter()
        .map(|c| enrich(c, &mut cache, false))
        .collect();

    if args.archived && (filter.is_none() || filter == Some(Harness::Claude)) {
        let archive_dir = agent_history_lib::archive_root_dir(history.claude_projects_dir());
        if archive_dir.exists() {
            let archive_reader = agent_history_lib::ChatReader::with_projects_dir(archive_dir);
            let archived_convos: Vec<ConversationItem> = archive_reader
                .list_conversations()?
                .iter()
                .map(|c| enrich(c, &mut cache, true))
                .collect();
            conversations.extend(archived_convos);
        }
    }

    conversations.sort_by(|a, b| b.created_at.cmp(&a.created_at));

    let total = conversations.len();
    Ok(ConversationListOutput {
        total,
        conversations,
    })
}
