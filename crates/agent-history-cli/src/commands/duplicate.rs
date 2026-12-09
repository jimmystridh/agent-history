use agent_history_lib::AgentHistory;
use anyhow::Result;
use clap::Args;

use crate::models::ActionOutput;

#[derive(Debug, Args)]
pub struct DuplicateArgs {
    /// Session ID to duplicate
    pub id: String,
}

pub fn execute(history: &AgentHistory, args: &DuplicateArgs) -> Result<ActionOutput> {
    let meta = super::find_session(history, &args.id)?;
    let outcome = history.duplicate(&meta)?;
    Ok(super::action_output("Duplicated", &meta, outcome))
}
