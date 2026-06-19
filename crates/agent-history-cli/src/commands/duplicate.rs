use agent_history_lib::{duplicate_session, AgentHistory};
use anyhow::Result;
use clap::Args;

use crate::models::ActionOutput;

#[derive(Debug, Args)]
pub struct DuplicateArgs {
    /// Session ID to duplicate
    pub id: String,
}

pub fn execute(history: &AgentHistory, args: &DuplicateArgs) -> Result<ActionOutput> {
    let meta = super::load_claude_meta(history, &args.id, true)?;

    let result = duplicate_session(&meta.file, meta.summary.as_deref())?;

    Ok(ActionOutput {
        action: "Duplicated".into(),
        id: args.id.clone(),
        original_path: result.original_path.display().to_string(),
        new_path: result.new_path.display().to_string(),
    })
}
