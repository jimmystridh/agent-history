use agent_history_lib::{Harness, ResumeCommand, Settings};
use anyhow::{anyhow, Result};

/// Runs the Harness in this terminal until it exits.
pub(crate) fn resume_session(
    harness: Harness,
    session_id: &str,
    session_path: &str,
    claude_command: &str,
) -> Result<()> {
    let command = match harness {
        Harness::Claude => claude_command.to_string(),
        other => Settings::discover().harness_command(other),
    };
    let resume = ResumeCommand::new(harness, &command, session_id, Some(session_path))
        .map_err(|error| anyhow!("{error}"))?;
    let status = resume
        .to_command()
        .status()
        .map_err(|error| anyhow!("Failed to execute resume command: {}", error))?;
    println!("Ran `{}`", resume.shell_line());
    if status.success() {
        Ok(())
    } else {
        Err(anyhow!(
            "Resume command exited with status: {}",
            status.code().unwrap_or(-1)
        ))
    }
}
