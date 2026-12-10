use std::sync::atomic::AtomicBool;

use agent_history_lib::semantic::{model, DownloadProgress};
use agent_history_lib::{AgentHistory, SemanticSearch, SemanticStatus};
use anyhow::{bail, Result};
use clap::{Args, Subcommand};

use super::search::{sync_semantic, Progress};
use crate::models::SemanticOutput;

#[derive(Debug, Args)]
pub struct SemanticArgs {
    #[command(subcommand)]
    pub change: Option<SemanticChange>,
}

#[derive(Debug, Clone, Copy, Subcommand)]
pub enum SemanticChange {
    /// Download the model (about 135 MB, once) and embed every session on
    /// this machine; nothing is sent anywhere
    On,
    /// Turn semantic search off: delete the model and the semantic index
    Off,
    /// Forget every embedded session and embed them all again
    Rebuild,
}

/// Reports semantic search's state, or turns it on, off, or rebuilds its
/// index.
pub fn execute(
    history: &AgentHistory,
    semantic: &SemanticSearch,
    args: &SemanticArgs,
    progress: &(dyn Fn(Progress) + Sync),
    downloading: &dyn Fn(DownloadProgress),
) -> Result<SemanticOutput> {
    let change = match args.change {
        None => None,
        Some(_) if semantic.status() == SemanticStatus::Unavailable => {
            bail!("Semantic search isn't available in this build of agent-history")
        }
        Some(SemanticChange::On) => {
            semantic.install(downloading, &AtomicBool::new(false))?;
            let embedded = embed(history, semantic, progress)?;
            Some(format!("Semantic search is on. {embedded}"))
        }
        Some(SemanticChange::Off) => {
            let freed = semantic.disk_bytes();
            semantic.remove()?;
            Some(format!(
                "Semantic search is off; freed {}",
                megabytes(freed)
            ))
        }
        Some(SemanticChange::Rebuild) => {
            if !semantic.is_on() {
                bail!("Semantic search is off; turn it on with `ah semantic on`");
            }
            semantic.open_index()?.clear()?;
            Some(format!("Rebuilt. {}", embed(history, semantic, progress)?))
        }
    };
    status(semantic, change)
}

fn embed(
    history: &AgentHistory,
    semantic: &SemanticSearch,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<String> {
    let mut everything = history.list_sessions(None);
    everything.extend(history.list_archived_sessions(None));
    let before = semantic.open_index()?.stats()?.sessions;
    let after = sync_semantic(history, semantic, &everything, progress)?
        .stats()?
        .sessions;
    Ok(if after < everything.len() && after == before {
        "Another agent-history window is embedding sessions; they become searchable as it goes."
            .to_string()
    } else {
        format!("Embedded {after} sessions.")
    })
}

fn status(semantic: &SemanticSearch, change: Option<String>) -> Result<SemanticOutput> {
    let status = semantic.status();
    let stats = if status == SemanticStatus::On && semantic.index_path().exists() {
        semantic.open_index()?.stats()?
    } else {
        Default::default()
    };
    Ok(SemanticOutput {
        change,
        status: match status {
            SemanticStatus::On => "on",
            SemanticStatus::Off => "off",
            SemanticStatus::Unavailable => "unavailable",
        }
        .to_string(),
        model: model::MODEL_ID.to_string(),
        download_bytes: SemanticSearch::download_bytes(),
        disk_bytes: semantic.disk_bytes(),
        sessions: stats.sessions,
        passages: stats.passages,
    })
}

pub fn megabytes(bytes: u64) -> String {
    format!("{} MB", (bytes + 500_000) / 1_000_000)
}

#[cfg(test)]
mod tests {
    use agent_history_lib::fixtures::build_fixture_home;

    use super::*;

    #[test]
    fn on_embeds_every_session_and_off_deletes_everything() {
        let home = tempfile::tempdir().unwrap();
        let history =
            AgentHistory::with_roots(build_fixture_home(home.path(), 1_790_000_000_000).unwrap());
        let semantic = SemanticSearch::with_stand_in_model(history.data_dir());
        let run = |change| {
            execute(
                &history,
                &semantic,
                &SemanticArgs { change },
                &|_| {},
                &|_| {},
            )
            .unwrap()
        };

        let on = run(Some(SemanticChange::On));
        assert_eq!(on.status, "on");
        assert!(on.sessions > 0);
        assert!(on.change.unwrap().starts_with("Semantic search is on"));

        let rebuilt = run(Some(SemanticChange::Rebuild));
        assert_eq!(rebuilt.sessions, on.sessions);

        run(Some(SemanticChange::Off));
        assert!(!semantic.index_path().exists());
    }

    #[test]
    fn status_without_a_change_reports_off_and_the_download_size() {
        let home = tempfile::tempdir().unwrap();
        let history =
            AgentHistory::with_roots(build_fixture_home(home.path(), 1_790_000_000_000).unwrap());
        let semantic = SemanticSearch::new(history.data_dir());

        let status = execute(
            &history,
            &semantic,
            &SemanticArgs { change: None },
            &|_| {},
            &|_| {},
        )
        .unwrap();

        assert_ne!(status.status, "on");
        assert_eq!(status.sessions, 0);
        assert_eq!(megabytes(status.download_bytes), "135 MB");
    }
}
