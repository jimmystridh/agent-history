use agent_history_lib::AgentHistory;
use anyhow::Result;
use clap::Args;

use crate::models::ActionOutput;

#[derive(Debug, Args)]
pub struct RepathArgs {
    /// Session ID to repath
    pub id: String,

    /// New project path
    pub path: String,
}

pub fn execute(history: &AgentHistory, args: &RepathArgs) -> Result<ActionOutput> {
    let meta = super::find_session(history, &args.id)?;
    let outcome = history.repath(&meta, &args.path)?;
    Ok(super::action_output("Repathed", &meta, outcome))
}
