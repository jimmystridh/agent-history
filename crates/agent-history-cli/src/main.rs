mod commands;
mod models;
mod output;

use std::io::IsTerminal;

use agent_history_lib::semantic::DownloadProgress;
use agent_history_lib::{AgentHistory, Harness, IndexProgress, SemanticSearch, Settings};
use anyhow::Result;
use clap::{Parser, Subcommand};

use commands::{
    archive, duplicate, export, label, list, rename, repath, resume, search, semantic, show, star,
    transfer, unarchive,
};
use output::{Formattable, OutputFormat};

#[derive(Parser)]
#[command(name = "ah")]
#[command(
    about = "Agent History - CLI for browsing agent coding session history (Claude Code, Codex, Droid, OpenCode, Antigravity)"
)]
#[command(version)]
struct Cli {
    /// Output format
    #[arg(short, long, value_enum, default_value_t = OutputFormat::Markdown, global = true)]
    format: OutputFormat,

    /// Only this harness
    #[arg(short = 'H', long, value_enum, global = true)]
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

    /// Search conversations with the search index the desktop app and TUI
    /// share, and by meaning when semantic search is on
    Search(search::SearchArgs),

    /// Sessions closest in meaning to a session (needs semantic search on)
    Similar(SimilarArgs),

    /// Semantic search: show its state, or turn it on, off, or rebuild it
    Semantic(semantic::SemanticArgs),

    /// Continue a session in its own agent: here, in a new terminal window,
    /// or print the command
    Resume(resume::ResumeArgs),

    /// Write a session as a standalone HTML page
    Export(export::ExportArgs),

    /// Copy a session into another harness's history format
    #[command(visible_alias = "convert")]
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

    /// List every label and how many sessions have it; rename, recolour or
    /// delete one
    Labels(label::LabelsArgs),
}

#[derive(clap::Args)]
struct SimilarArgs {
    /// Session ID to find similar sessions for
    id: String,

    /// Show at most this many results
    #[arg(short = 'n', long, default_value_t = 20)]
    limit: usize,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let history = AgentHistory::new();
    let filter = cli.harness.map(Harness::from);
    let semantic = SemanticSearch::for_history(&history);

    let output = match &cli.command {
        Commands::List(args) => list::execute(&history, filter, args)?.format(cli.format)?,
        Commands::Show(args) => show::execute(&history, filter, args)?.format(cli.format)?,
        Commands::Search(args) => {
            search::execute(&history, &semantic, filter, args, &search_progress())?
                .format(cli.format)?
        }
        Commands::Similar(args) => search::similar(
            &history,
            &semantic,
            filter,
            &args.id,
            args.limit,
            &search_progress(),
        )?
        .format(cli.format)?,
        Commands::Semantic(args) => semantic::execute(
            &history,
            &semantic,
            args,
            &search_progress(),
            &download_progress(),
        )?
        .format(cli.format)?,
        Commands::Resume(args) => match resume::execute(&history, &Settings::discover(), args)? {
            resume::Resumed::Report(output) => output.format(cli.format)?,
            resume::Resumed::RunHere(command) => return resume::run_here(command),
        },
        Commands::Export(args) => export::execute(&history, args)?.format(cli.format)?,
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
        Commands::Labels(args) => label::labels(&history, args)?.format(cli.format)?,
    };

    print!("{}", output);
    Ok(())
}

/// Reports a search's slow steps on stderr, when it is a terminal: the
/// first search on a large history indexes every Session, and
/// `--tool-output` reads them all.
fn search_progress() -> impl Fn(search::Progress) + Sync {
    let shown = std::io::stderr().is_terminal();
    move |progress| {
        let (step, done, total) = match progress {
            search::Progress::Indexing(IndexProgress { done, total }) => {
                ("Indexing sessions for search", done, total)
            }
            search::Progress::Embedding(IndexProgress { done, total }) => {
                ("Embedding sessions for semantic search", done, total)
            }
            search::Progress::ScanningToolOutput { done, total } => {
                ("Searching tool output", done, total)
            }
        };
        if !shown || total == 0 {
            return;
        }
        if done == total {
            eprint!("\r\x1b[2K");
        } else if done % 25 == 0 {
            eprint!("\r\x1b[2K{step}: {done}/{total}");
        }
    }
}

/// Reports the model download on stderr, when it is a terminal.
fn download_progress() -> impl Fn(DownloadProgress) {
    let shown = std::io::stderr().is_terminal();
    let last = std::cell::Cell::new(u64::MAX);
    move |DownloadProgress { done, total }| {
        if !shown || total == 0 {
            return;
        }
        let megabytes = done / 1_000_000;
        if done == total {
            eprint!("\r\x1b[2K");
        } else if megabytes != last.replace(megabytes) {
            eprint!(
                "\r\x1b[2KDownloading the semantic search model: {megabytes} of {} MB",
                total / 1_000_000
            );
        }
    }
}
