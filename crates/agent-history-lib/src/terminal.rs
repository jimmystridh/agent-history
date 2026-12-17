//! Opening a Resume command in a terminal app. The command runs in the
//! user's login shell, which stays open after the agent exits.

use std::path::Path;
use std::process::Command;

use crate::resume::ResumeCommand;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terminal {
    Ghostty,
    ITerm,
    Apple,
}

impl Terminal {
    pub const ALL: [Terminal; 3] = [Terminal::Ghostty, Terminal::ITerm, Terminal::Apple];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ghostty => "Ghostty",
            Self::ITerm => "iTerm",
            Self::Apple => "Terminal",
        }
    }

    pub fn setting(self) -> &'static str {
        match self {
            Self::Ghostty => "ghostty",
            Self::ITerm => "iterm",
            Self::Apple => "terminal",
        }
    }

    pub fn from_setting(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|terminal| terminal.setting() == value)
    }

    fn bundle(self) -> &'static str {
        match self {
            Self::Ghostty => "Ghostty.app",
            Self::ITerm => "iTerm.app",
            Self::Apple => "Utilities/Terminal.app",
        }
    }

    pub fn is_installed(self) -> bool {
        let system = Path::new("/Applications").join(self.bundle());
        let system_utilities = Path::new("/System/Applications").join(self.bundle());
        let user = dirs_home().map(|home| home.join("Applications").join(self.bundle()));
        system.exists() || system_utilities.exists() || user.is_some_and(|path| path.exists())
    }

    /// The preferred terminal if installed, else the first installed one.
    pub fn choose(preferred: Option<Terminal>) -> Terminal {
        preferred
            .filter(|terminal| terminal.is_installed())
            .or_else(|| {
                Self::ALL
                    .into_iter()
                    .find(|terminal| terminal.is_installed())
            })
            .unwrap_or(Terminal::Apple)
    }

    pub fn launch(self, resume: &ResumeCommand) -> std::io::Result<()> {
        let mut command = self.command(resume);
        let status = command.status()?;
        if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!(
                "{} exited with {status}",
                self.label()
            )))
        }
    }

    fn command(self, resume: &ResumeCommand) -> Command {
        let line = resume.shell_line();
        match self {
            Self::Ghostty => {
                let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
                let keep_open = format!("{line}; exec {} -l", shell_quote(&shell));
                let mut command = Command::new("open");
                command.args(["-na", "Ghostty", "--args"]);
                if let Some(dir) = &resume.working_directory {
                    command.arg(format!("--working-directory={}", dir.display()));
                }
                command.args(["-e", &shell, "-lc", &keep_open]);
                command
            }
            Self::ITerm => osascript(&format!(
                "tell application \"iTerm\"\n\
                 activate\n\
                 set newWindow to (create window with default profile)\n\
                 tell current session of newWindow to write text \"{}\"\n\
                 end tell",
                applescript_string(&line)
            )),
            Self::Apple => osascript(&format!(
                "tell application \"Terminal\"\n\
                 activate\n\
                 do script \"{}\"\n\
                 end tell",
                applescript_string(&line)
            )),
        }
    }
}

fn osascript(script: &str) -> Command {
    let mut command = Command::new("osascript");
    command.args(["-e", script]);
    command
}

fn applescript_string(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

fn shell_quote(text: &str) -> String {
    shlex::try_quote(text)
        .map(|quoted| quoted.into_owned())
        .unwrap_or_else(|_| text.to_string())
}

fn dirs_home() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(std::path::PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::harness::Harness;

    #[cfg(unix)]
    fn resume(dir: &Path) -> ResumeCommand {
        ResumeCommand::new(Harness::Claude, "claude", "abc", dir.to_str()).unwrap()
    }

    #[cfg(unix)]
    fn quoted_dir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("my \"proj\"")
            .tempdir()
            .unwrap()
    }

    // Windows forbids `"` in folder names; these terminals are macOS-only.
    #[cfg(unix)]
    #[test]
    fn applescript_commands_escape_quotes() {
        let dir = quoted_dir();
        let command = Terminal::Apple.command(&resume(dir.path()));
        let script = command
            .get_args()
            .nth(1)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(script.contains("do script \"cd "), "{script}");
        assert!(
            script.contains("\\\""),
            "quotes inside the line are escaped: {script}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn ghostty_opens_a_new_instance_in_the_working_directory() {
        let dir = quoted_dir();
        let command = Terminal::Ghostty.command(&resume(dir.path()));
        let args: Vec<String> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(&args[..3], ["-na", "Ghostty", "--args"]);
        assert_eq!(
            args[3],
            format!("--working-directory={}", dir.path().display())
        );
        assert!(args.last().unwrap().contains("claude --resume abc"));
    }

    #[test]
    fn settings_round_trip() {
        for terminal in Terminal::ALL {
            assert_eq!(Terminal::from_setting(terminal.setting()), Some(terminal));
        }
    }
}
