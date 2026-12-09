use agent_history_lib::AgentHistory;
use anyhow::Result;
use clap::Args;

use crate::models::ActionOutput;

#[derive(Debug, Args)]
pub struct UnarchiveArgs {
    /// Session ID to unarchive
    pub id: String,
}

pub fn execute(history: &AgentHistory, args: &UnarchiveArgs) -> Result<ActionOutput> {
    let meta = super::find_session(history, &args.id)?;
    let outcome = history.unarchive(&meta)?;
    Ok(super::action_output("Unarchived", &meta, outcome))
}
