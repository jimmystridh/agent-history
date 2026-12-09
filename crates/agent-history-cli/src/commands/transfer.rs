use agent_history_lib::{transfer_session, AgentHistory, ConversationMeta, Harness};
use anyhow::{anyhow, Result};
use clap::{Args, ValueEnum};

use crate::models::TransferOutput;

#[derive(Debug, Args)]
pub struct TransferArgs {
    /// Session ID to transfer
    pub id: String,

    /// Target harness format to write
    #[arg(long, value_enum)]
    pub to: TransferTarget,

    /// Include archived Claude Code sessions as possible sources
    #[arg(short, long)]
    pub archived: bool,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum TransferTarget {
    Claude,
    Codex,
    Droid,
}

impl From<TransferTarget> for Harness {
    fn from(value: TransferTarget) -> Self {
        match value {
            TransferTarget::Claude => Harness::Claude,
            TransferTarget::Codex => Harness::Codex,
            TransferTarget::Droid => Harness::Droid,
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
    let result = transfer_session(&source, &messages, args.to.into())?;

    Ok(TransferOutput {
        action: "Transferred".to_string(),
        source_id: result.original_id,
        new_id: result.new_id,
        source_harness: result.source_harness,
        target_harness: result.target_harness,
        original_path: result.original_path.display().to_string(),
        new_path: result.new_path.display().to_string(),
        message_count: result.message_count,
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
            if args.archived && (filter.is_none() || filter == Some(Harness::Claude)) {
                history.find_archived_by_id(&args.id)
            } else {
                None
            }
        })
        .ok_or_else(|| {
            let archive_hint = if args.archived {
                ""
            } else {
                " (use --archived to include Claude Code archives)"
            };
            anyhow!("Session not found: {}{}", args.id, archive_hint)
        })
}
