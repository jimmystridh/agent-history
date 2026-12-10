use agent_history_lib::{
    copy_session, open_in_claude_desktop, AgentHistory, ConversationMeta, Destination, Harness,
    TransferRoots,
};
use anyhow::{anyhow, Result};
use clap::{Args, ValueEnum};

use crate::models::TransferOutput;

#[derive(Debug, Args)]
pub struct TransferArgs {
    /// Session ID to transfer
    pub id: String,

    /// Where the copy goes: Claude Code's terminal history (claude), the
    /// Claude desktop app's Code tab (claude-desktop), Codex or Droid
    #[arg(long, value_enum)]
    pub to: TransferTarget,

    /// Include archived sessions as possible sources
    #[arg(short, long)]
    pub archived: bool,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum TransferTarget {
    Claude,
    ClaudeDesktop,
    Codex,
    Droid,
}

impl From<TransferTarget> for Destination {
    fn from(value: TransferTarget) -> Self {
        match value {
            TransferTarget::Claude => Destination::ClaudeTerminal,
            TransferTarget::ClaudeDesktop => Destination::ClaudeDesktop,
            TransferTarget::Codex => Destination::Codex,
            TransferTarget::Droid => Destination::Droid,
        }
    }
}

pub fn execute(
    history: &AgentHistory,
    filter: Option<Harness>,
    args: &TransferArgs,
) -> Result<TransferOutput> {
    let source = find_source_session(history, filter, args)?;
    let messages = history.get_transcript_for(&source.locator())?;
    let result = copy_session(
        &source,
        &messages,
        args.to.into(),
        &TransferRoots::discover(),
    )?;

    Ok(TransferOutput {
        action: "Transferred".to_string(),
        source_id: result.original_id,
        new_id: result.new_id,
        source_harness: result.source_harness,
        target_harness: result.target_harness,
        original_path: result.original_path.display().to_string(),
        new_path: result.new_path.display().to_string(),
        message_count: result.message_count,
        desktop_app: result.desktop_link.as_deref().map(|link| {
            match open_in_claude_desktop(link) {
                Ok(()) => "opening it".to_string(),
                Err(error) => format!(
                    "couldn't ask it to open the copy ({error}); it shows there after the app restarts"
                ),
            }
        }),
    })
}

fn find_source_session(
    history: &AgentHistory,
    filter: Option<Harness>,
    args: &TransferArgs,
) -> Result<ConversationMeta> {
    history
        .list_sessions(filter)
        .into_iter()
        .find(|meta| meta.id == args.id)
        .or_else(|| {
            args.archived
                .then(|| history.find_archived_by_id(&args.id))
                .flatten()
                .filter(|meta| filter.is_none_or(|harness| harness == meta.harness))
        })
        .ok_or_else(|| {
            let archive_hint = if args.archived {
                ""
            } else {
                " (use --archived to include archived sessions)"
            };
            anyhow!("Session not found: {}{}", args.id, archive_hint)
        })
}
