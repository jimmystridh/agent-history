use agent_history_lib::AgentHistory;
use anyhow::Result;
use clap::Args;

use crate::models::ActionOutput;

#[derive(Debug, Args)]
pub struct RenameArgs {
    /// Session ID to rename
    pub id: String,

    /// New title/name for the session
    pub name: String,
}

pub fn execute(history: &AgentHistory, args: &RenameArgs) -> Result<ActionOutput> {
    let meta = super::find_session(history, &args.id)?;
    let outcome = history.rename(&meta, &args.name)?;
    Ok(super::action_output("Renamed", &meta, outcome))
}
