mod commands;
mod models;
mod output;

use agent_history_lib::{AgentHistory, Harness};
use anyhow::Result;
use clap::{Parser, Subcommand};

use commands::{
    archive, duplicate, label, list, rename, repath, search, show, star, transfer, unarchive,
};
use output::{Formattable, OutputFormat};

#[derive(Parser)]
#[command(name = "ah")]
#[command(
    about = "Agent History - CLI for browsing agent coding session history (Claude Code, Codex, Droid, OpenCode)"
)]
#[command(version)]
struct Cli {
    /// Output format
    #[arg(short, long, value_enum, default_value_t = OutputFormat::Markdown)]
    format: OutputFormat,

    /// Filter to a single harness. Repeatable values: claude, codex, droid, opencode.
    #[arg(short = 'H', long, value_enum)]
    harness: Option<HarnessArg>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug)]
enum HarnessArg {
    Claude,
    Codex,
    Droid,
    Opencode,
    Antigravity,
}

impl From<HarnessArg> for Harness {
    fn from(value: HarnessArg) -> Self {
        match value {
            HarnessArg::Claude => Harness::Claude,
            HarnessArg::Codex => Harness::Codex,
            HarnessArg::Droid => Harness::Droid,
            HarnessArg::Opencode => Harness::Opencode,
            HarnessArg::Antigravity => Harness::Antigravity,
        }
    }
}

#[derive(Subcommand)]
enum Commands {
    /// List conversations
    List(list::ListArgs),

    /// Show a conversation's messages
    Show(show::ShowArgs),

    /// Search conversations by content or summary
    Search(search::SearchArgs),

    /// Copy a session into another harness's history format
    Transfer(transfer::TransferArgs),

    /// Rename a session (update summary) (Claude Code, Codex, Antigravity)
    Rename(rename::RenameArgs),

    /// Archive a session (Claude Code, Codex, Antigravity)
    Archive(archive::ArchiveArgs),

    /// Restore an archived session (Claude Code, Codex, Antigravity)
    Unarchive(unarchive::UnarchiveArgs),

    /// Duplicate a session (Claude Code, Codex)
    Duplicate(duplicate::DuplicateArgs),

    /// Change a session's project path (Claude Code, Codex)
    Repath(repath::RepathArgs),

    /// Star a session, for every frontend (any harness)
    Star(star::StarArgs),

    /// Remove a session's star
    Unstar(star::StarArgs),

    /// Label a session, for every frontend (any harness); new labels are created
    Label(label::LabelArgs),

    /// Take labels off a session
    Unlabel(label::LabelArgs),

    /// List every label and how many sessions have it
    Labels,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let history = AgentHistory::new();
    let filter = cli.harness.map(Harness::from);

    let output = match &cli.command {
        Commands::List(args) => list::execute(&history, filter, args)?.format(cli.format)?,
        Commands::Show(args) => show::execute(&history, filter, args)?.format(cli.format)?,
        Commands::Search(args) => search::execute(&history, filter, args)?.format(cli.format)?,
        Commands::Transfer(args) => {
            transfer::execute(&history, filter, args)?.format(cli.format)?
        }
        Commands::Rename(args) => rename::execute(&history, args)?.format(cli.format)?,
        Commands::Archive(args) => archive::execute(&history, args)?.format(cli.format)?,
        Commands::Unarchive(args) => unarchive::execute(&history, args)?.format(cli.format)?,
        Commands::Duplicate(args) => duplicate::execute(&history, args)?.format(cli.format)?,
        Commands::Repath(args) => repath::execute(&history, args)?.format(cli.format)?,
        Commands::Star(args) => star::execute(&history, args, true)?.format(cli.format)?,
        Commands::Unstar(args) => star::execute(&history, args, false)?.format(cli.format)?,
        Commands::Label(args) => label::execute(&history, args, true)?.format(cli.format)?,
        Commands::Unlabel(args) => label::execute(&history, args, false)?.format(cli.format)?,
        Commands::Labels => label::list(&history).format(cli.format)?,
    };

    print!("{}", output);
    Ok(())
}
