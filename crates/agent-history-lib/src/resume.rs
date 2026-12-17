//! The command that continues a Session in its own Harness.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{HistoryError, Result};
use crate::harness::Harness;
use crate::reader::ConversationMeta;
use crate::settings::Settings;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeCommand {
    /// Program followed by its arguments.
    pub argv: Vec<String>,
    /// Where to run it; `None` when the Working directory is unknown or gone.
    pub working_directory: Option<PathBuf>,
}

impl ResumeCommand {
    pub fn for_session(meta: &ConversationMeta, settings: &Settings) -> Result<Self> {
        Self::new(
            meta.harness,
            &settings.harness_command(meta.harness),
            &meta.id,
            meta.path.as_deref(),
        )
    }

    /// `harness_command` may carry its own arguments and quoting, e.g.
    /// `env FOO='a b' claude --model sonnet`.
    pub fn new(
        harness: Harness,
        harness_command: &str,
        session_id: &str,
        working_directory: Option<&str>,
    ) -> Result<Self> {
        let command = harness_command.trim();
        if command.is_empty() {
            return Err(HistoryError::Unsupported("empty resume command".into()));
        }
        let mut argv = shlex::split(command).ok_or_else(|| {
            HistoryError::Unsupported("resume command has an unterminated quote".into())
        })?;
        argv.extend(resume_args(harness, session_id));
        let working_directory = working_directory
            .filter(|dir| !dir.is_empty() && Path::new(dir).is_dir())
            .map(PathBuf::from);
        Ok(Self {
            argv,
            working_directory,
        })
    }

    /// A line to paste into a shell: `cd '/repo' && claude --resume <id>`.
    pub fn shell_line(&self) -> String {
        let command = shlex::try_join(self.argv.iter().map(String::as_str))
            .unwrap_or_else(|_| self.argv.join(" "));
        match &self.working_directory {
            Some(dir) => {
                let dir = dir.display().to_string();
                let quoted = shlex::try_quote(&dir)
                    .map(|q| q.into_owned())
                    .unwrap_or(dir);
                format!("cd {quoted} && {command}")
            }
            None => command,
        }
    }

    pub fn to_command(&self) -> Command {
        let mut command = Command::new(&self.argv[0]);
        command.args(&self.argv[1..]);
        if let Some(dir) = &self.working_directory {
            command.current_dir(dir);
        }
        command
    }
}

fn resume_args(harness: Harness, session_id: &str) -> [String; 2] {
    let flag = match harness {
        Harness::Claude | Harness::Droid => "--resume",
        Harness::Codex => "resume",
        Harness::Opencode => "--session",
        Harness::Antigravity => "--conversation",
    };
    [flag.into(), session_id.into()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_quoted_arguments_of_configured_command() {
        let resume = ResumeCommand::new(
            Harness::Claude,
            "env FOO='hello world' claude --model \"sonnet latest\"",
            "abc",
            None,
        )
        .expect("valid");
        assert_eq!(
            resume.argv,
            [
                "env",
                "FOO=hello world",
                "claude",
                "--model",
                "sonnet latest",
                "--resume",
                "abc"
            ]
        );
    }

    #[test]
    fn shell_line_quotes_directory_and_arguments() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let dir = temp.path().join("my repo");
        std::fs::create_dir_all(&dir).expect("dir");
        let resume =
            ResumeCommand::new(Harness::Codex, "codex", "id-1", dir.to_str()).expect("valid");
        let quoted_dir = shlex::try_quote(dir.to_str().unwrap()).unwrap();
        assert_eq!(
            resume.shell_line(),
            format!("cd {quoted_dir} && codex resume id-1")
        );
        #[cfg(unix)]
        assert!(quoted_dir.starts_with('\''), "{quoted_dir}");
    }

    #[test]
    fn missing_directory_is_dropped() {
        let resume = ResumeCommand::new(Harness::Opencode, "opencode", "s", Some("/not/here"))
            .expect("valid");
        assert_eq!(resume.working_directory, None);
        assert_eq!(resume.shell_line(), "opencode --session s");
    }

    #[test]
    fn rejects_empty_and_unterminated_commands() {
        assert!(ResumeCommand::new(Harness::Claude, "  ", "x", None).is_err());
        assert!(ResumeCommand::new(Harness::Claude, "claude 'oops", "x", None).is_err());
    }
}
