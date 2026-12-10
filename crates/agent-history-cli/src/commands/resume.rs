use agent_history_lib::{AgentHistory, ResumeCommand, SessionOperation, Settings, Terminal};
use anyhow::{anyhow, bail, Context, Result};
use clap::{Args, ValueEnum};

use crate::models::ResumeOutput;

#[derive(Debug, Args)]
pub struct ResumeArgs {
    /// Session ID to resume
    pub id: String,

    /// Open it in a new terminal window instead of here; without a name,
    /// the terminal chosen in the desktop app's Settings, else the first
    /// one installed
    #[arg(short, long, value_enum, value_name = "APP", num_args = 0..=1)]
    pub terminal: Option<Option<TerminalArg>>,

    /// Only print the command, to paste into a shell
    #[arg(short, long, conflicts_with = "terminal")]
    pub print: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum TerminalArg {
    Ghostty,
    Iterm,
    Terminal,
}

impl From<TerminalArg> for Terminal {
    fn from(value: TerminalArg) -> Self {
        match value {
            TerminalArg::Ghostty => Terminal::Ghostty,
            TerminalArg::Iterm => Terminal::ITerm,
            TerminalArg::Terminal => Terminal::Apple,
        }
    }
}

/// What `execute` leaves for `main`: a report to print, or the agent to run
/// in this terminal once nothing else needs printing.
pub enum Resumed {
    Report(ResumeOutput),
    RunHere(ResumeCommand),
}

pub fn execute(history: &AgentHistory, settings: &Settings, args: &ResumeArgs) -> Result<Resumed> {
    let meta = super::find_session(history, &args.id)?;
    if !history.supports(&meta, SessionOperation::Resume) {
        bail!(
            "{} sessions of this kind can't be resumed from a terminal",
            meta.harness.label()
        );
    }
    let resume = ResumeCommand::for_session(&meta, settings)?;
    let report = |opened_in: Option<Terminal>| ResumeOutput {
        id: meta.id.clone(),
        harness: meta.harness,
        command: resume.shell_line(),
        working_directory: resume
            .working_directory
            .as_ref()
            .map(|dir| dir.display().to_string()),
        opened_in: opened_in.map(|terminal| terminal.label().to_string()),
    };
    if args.print {
        return Ok(Resumed::Report(report(None)));
    }
    let Some(asked) = args.terminal else {
        return Ok(Resumed::RunHere(resume));
    };
    let terminal = match asked {
        Some(asked) => Terminal::from(asked),
        None => Terminal::choose(
            settings
                .terminal()
                .as_deref()
                .and_then(Terminal::from_setting),
        ),
    };
    if !terminal.is_installed() {
        bail!("{} isn't installed", terminal.label());
    }
    terminal
        .launch(&resume)
        .with_context(|| format!("couldn't open {}", terminal.label()))?;
    Ok(Resumed::Report(report(Some(terminal))))
}

/// Runs the agent in this terminal, in the Session's Working directory, and
/// returns only if it couldn't be started (Unix) or once it exits (elsewhere).
pub fn run_here(resume: ResumeCommand) -> Result<()> {
    let program = resume.argv[0].clone();
    let mut command = resume.to_command();
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = command.exec();
        Err(anyhow!("couldn't start {program}: {error}"))
    }
    #[cfg(not(unix))]
    {
        let status = command
            .status()
            .map_err(|error| anyhow!("couldn't start {program}: {error}"))?;
        std::process::exit(status.code().unwrap_or(1));
    }
}

#[cfg(test)]
mod tests {
    use agent_history_lib::fixtures::build_fixture_home;
    use agent_history_lib::Harness;

    use super::*;

    fn history_and_settings(home: &std::path::Path) -> (AgentHistory, Settings) {
        let roots = build_fixture_home(home, 1_790_000_000_000).unwrap();
        (
            AgentHistory::with_roots(roots),
            Settings::at(home.join("config.json")),
        )
    }

    fn print(id: &str) -> ResumeArgs {
        ResumeArgs {
            id: id.to_string(),
            terminal: None,
            print: true,
        }
    }

    #[test]
    fn printed_commands_use_the_configured_harness_command() {
        let home = tempfile::tempdir().unwrap();
        let (history, settings) = history_and_settings(home.path());
        settings
            .set_harness_command(Harness::Codex, "codex --profile work")
            .unwrap();
        let codex = history.list_sessions(Some(Harness::Codex))[0].clone();

        let Resumed::Report(output) = execute(&history, &settings, &print(&codex.id)).unwrap()
        else {
            panic!("--print reports the command");
        };
        assert!(
            output
                .command
                .ends_with(&format!("codex --profile work resume {}", codex.id)),
            "{}",
            output.command
        );
        assert_eq!(output.opened_in, None);
    }

    #[test]
    fn without_print_or_terminal_the_agent_runs_here() {
        let home = tempfile::tempdir().unwrap();
        let (history, settings) = history_and_settings(home.path());
        let claude = history.list_sessions(Some(Harness::Claude))[0].clone();
        let args = ResumeArgs {
            id: claude.id.clone(),
            terminal: None,
            print: false,
        };
        let Resumed::RunHere(resume) = execute(&history, &settings, &args).unwrap() else {
            panic!("the agent runs in this terminal");
        };
        assert_eq!(resume.argv, ["claude", "--resume", claude.id.as_str()]);
    }

    #[test]
    fn unknown_sessions_are_refused() {
        let home = tempfile::tempdir().unwrap();
        let (history, settings) = history_and_settings(home.path());
        assert!(execute(&history, &settings, &print("no-such-session")).is_err());
    }
}
