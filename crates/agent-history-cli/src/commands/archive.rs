use agent_history_lib::{archive_session, AgentHistory};
use anyhow::Result;
use clap::Args;

use crate::models::ActionOutput;

#[derive(Debug, Args)]
pub struct ArchiveArgs {
    /// Session ID to archive
    pub id: String,
}

pub fn execute(history: &AgentHistory, args: &ArchiveArgs) -> Result<ActionOutput> {
    let (meta, _) = history
        .claude_reader()
        .get_transcript_by_id(&args.id)
        .map_err(|_| anyhow::anyhow!("Claude Code session not found: {}", args.id))?;

    let result = archive_session(&meta.file, history.claude_projects_dir())?;

    Ok(ActionOutput {
        action: "Archived".into(),
        id: args.id.clone(),
        original_path: result.original_path.display().to_string(),
        new_path: result.new_path.display().to_string(),
    })
}
