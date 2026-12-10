use std::collections::HashSet;

use agent_history_lib::{AgentHistory, ConversationMeta, Harness, SessionIndexCache};
use anyhow::Result;
use clap::Args;

use crate::models::{ConversationItem, ConversationListOutput};

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Include archived Claude Code conversations
    #[arg(short, long)]
    pub archived: bool,

    /// Only starred conversations
    #[arg(short, long)]
    pub starred: bool,
}

fn enrich(
    conv: &ConversationMeta,
    cache: &mut SessionIndexCache,
    archived: bool,
    stars: &HashSet<(Harness, String)>,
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
        is_mission: conv.kind.is_factory_mission(),
        starred: stars.contains(&(conv.harness, conv.id.clone())),
    }
}

pub fn execute(
    history: &AgentHistory,
    filter: Option<Harness>,
    args: &ListArgs,
) -> Result<ConversationListOutput> {
    let mut cache = SessionIndexCache::new();
    let stars = history.stars().read();

    let mut conversations: Vec<ConversationItem> = history
        .list_sessions(filter)
        .iter()
        .map(|c| enrich(c, &mut cache, false, &stars))
        .collect();

    if args.archived && (filter.is_none() || filter == Some(Harness::Claude)) {
        let archived_convos: Vec<ConversationItem> = history
            .list_archived_sessions(filter)
            .iter()
            .map(|c| enrich(c, &mut cache, true, &stars))
            .collect();
        conversations.extend(archived_convos);
    }

    if args.starred {
        conversations.retain(|conv| conv.starred);
    }
    conversations.sort_by_key(|conv| std::cmp::Reverse(conv.created_at));

    let total = conversations.len();
    Ok(ConversationListOutput {
        total,
        conversations,
    })
}
