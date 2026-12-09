use agent_history_lib::AgentHistory;
use anyhow::Result;
use clap::Args;

use crate::models::ActionOutput;

#[derive(Debug, Args)]
pub struct ArchiveArgs {
    /// Session ID to archive
    pub id: String,
}

pub fn execute(history: &AgentHistory, args: &ArchiveArgs) -> Result<ActionOutput> {
    let meta = super::find_session(history, &args.id)?;
    let outcome = history.archive(&meta)?;
    Ok(super::action_output("Archived", &meta, outcome))
}
