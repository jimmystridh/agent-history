use agent_history_lib::{archive_root_dir, unarchive_session, AgentHistory};
use anyhow::Result;
use clap::Args;

use crate::models::ActionOutput;

#[derive(Debug, Args)]
pub struct UnarchiveArgs {
    /// Session ID to unarchive
    pub id: String,
}

pub fn execute(history: &AgentHistory, args: &UnarchiveArgs) -> Result<ActionOutput> {
    let archive_dir = archive_root_dir(history.claude_projects_dir());

    if !archive_dir.exists() {
        return Err(anyhow::anyhow!("No archive directory found"));
    }

    let meta = super::archived_claude_meta(history, &args.id)?;

    let result = unarchive_session(&meta.file, &archive_dir, history.claude_projects_dir())?;

    Ok(ActionOutput {
        action: "Unarchived".into(),
        id: args.id.clone(),
        original_path: result.original_path.display().to_string(),
        new_path: result.new_path.display().to_string(),
    })
}
