use agent_history_lib::{archive_root_dir, repath_session, AgentHistory};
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
    let (meta, _) = match history.claude_reader().get_messages_by_id(&args.id) {
        Ok(r) => r,
        Err(_) => {
            let archive_dir = archive_root_dir(history.claude_projects_dir());
            if archive_dir.exists() {
                let archive_reader = agent_history_lib::ChatReader::with_projects_dir(archive_dir);
                archive_reader
                    .get_messages_by_id(&args.id)
                    .map_err(|_| anyhow::anyhow!("Claude Code session not found: {}", args.id))?
            } else {
                return Err(anyhow::anyhow!(
                    "Claude Code session not found: {}",
                    args.id
                ));
            }
        }
    };

    let result = repath_session(&meta.file, &args.path, history.claude_projects_dir())?;

    Ok(ActionOutput {
        action: "Repathed".into(),
        id: args.id.clone(),
        original_path: result.original_path.display().to_string(),
        new_path: result.new_path.display().to_string(),
    })
}
