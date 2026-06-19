use agent_history_lib::Harness;
use anyhow::{anyhow, Result};
use std::path::Path;
use std::process::Command;

use crate::config::{load_codex_command_pref, load_droid_command_pref, load_opencode_command_pref};

pub(crate) fn resume_session(
    harness: Harness,
    session_id: &str,
    session_path: &str,
    claude_command: &str,
) -> Result<()> {
    match harness {
        Harness::Claude => resume_claude_session(claude_command, session_id, session_path),
        Harness::Codex => {
            resume_codex_session(&load_codex_command_pref(), session_id, session_path)
        }
        Harness::Droid => {
            resume_droid_session(&load_droid_command_pref(), session_id, session_path)
        }
        Harness::Opencode => {
            resume_opencode_session(&load_opencode_command_pref(), session_id, session_path)
        }
    }
}

fn resume_claude_session(claude_command: &str, session_id: &str, session_path: &str) -> Result<()> {
    run_resume_command(claude_command, &["--resume", session_id], session_path)
}

fn resume_codex_session(codex_command: &str, session_id: &str, session_path: &str) -> Result<()> {
    run_resume_command(codex_command, &["resume", session_id], session_path)
}

fn resume_droid_session(droid_command: &str, session_id: &str, session_path: &str) -> Result<()> {
    run_resume_command(droid_command, &["--resume", session_id], session_path)
}

fn resume_opencode_session(
    opencode_command: &str,
    session_id: &str,
    session_path: &str,
) -> Result<()> {
    run_resume_command(opencode_command, &["--session", session_id], session_path)
}

fn run_resume_command(command: &str, extra_args: &[&str], session_path: &str) -> Result<()> {
    let command_parts = split_resume_command(command)?;

    let program = &command_parts[0];
    let mut cmd = Command::new(program);

    if command_parts.len() > 1 {
        cmd.args(&command_parts[1..]);
    }

    if !session_path.is_empty() && Path::new(session_path).exists() {
        cmd.current_dir(session_path);
    }

    cmd.args(extra_args);

    match cmd.status() {
        Ok(exit_status) => {
            let full_command = format!("{} {}", command, extra_args.join(" "));
            let directory = if !session_path.is_empty() && Path::new(session_path).exists() {
                session_path
            } else {
                "current directory"
            };

            println!("Ran `{}` in directory {}", full_command, directory);

            if exit_status.success() {
                Ok(())
            } else {
                Err(anyhow!(
                    "Resume command exited with status: {}",
                    exit_status.code().unwrap_or(-1)
                ))
            }
        }
        Err(error) => Err(anyhow!("Failed to execute resume command: {}", error)),
    }
}

fn split_resume_command(command: &str) -> Result<Vec<String>> {
    let command = command.trim();
    if command.is_empty() {
        return Err(anyhow!("Empty command string"));
    }

    shlex::split(command).ok_or_else(|| anyhow!("Invalid command string: unterminated quote"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_resume_command_preserves_quoted_args() {
        let parts = split_resume_command("env FOO='hello world' claude --model \"sonnet latest\"")
            .expect("valid command");

        assert_eq!(
            parts,
            vec![
                "env",
                "FOO=hello world",
                "claude",
                "--model",
                "sonnet latest"
            ]
        );
    }

    #[test]
    fn split_resume_command_rejects_empty_input() {
        let error = split_resume_command("   ").expect_err("empty command should fail");

        assert!(
            error.to_string().contains("Empty command string"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn split_resume_command_rejects_unterminated_quotes() {
        let error = split_resume_command("claude --model 'sonnet").expect_err("invalid command");

        assert!(
            error.to_string().contains("unterminated quote"),
            "unexpected error: {error}"
        );
    }
}
