use agent_history_lib::{repath_session, AgentHistory};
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
    let meta = super::load_claude_meta(history, &args.id, true)?;

    let result = repath_session(&meta.file, &args.path, history.claude_projects_dir())?;

    Ok(ActionOutput {
        action: "Repathed".into(),
        id: args.id.clone(),
        original_path: result.original_path.display().to_string(),
        new_path: result.new_path.display().to_string(),
    })
}
