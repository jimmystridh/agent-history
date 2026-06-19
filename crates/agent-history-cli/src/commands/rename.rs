use agent_history_lib::{rename_session, update_custom_title, AgentHistory};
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
    let meta = super::load_claude_meta(history, &args.id, true)?;

    let result = rename_session(&meta.file, &args.name)?;

    if let Err(e) = update_custom_title(&meta.file, &args.name) {
        eprintln!("Warning: Could not update sessions-index.json: {}", e);
    }

    Ok(ActionOutput {
        action: "Renamed".into(),
        id: args.id.clone(),
        original_path: result.original_path.display().to_string(),
        new_path: result.new_path.display().to_string(),
    })
}
