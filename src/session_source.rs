use agent_history_lib::{AgentHistory, Harness, SessionLocator, SessionScope, Transcript};
use anyhow::Result;
use std::path::PathBuf;

use crate::rows::{load_missing_last_message_times, sort_rows_by, RowItem, SortKey};

#[derive(Clone, Debug)]
pub(crate) enum SessionSource {
    Live {
        claude_projects_dir: PathBuf,
        harness_filter: Option<Harness>,
    },
    Archive {
        base_projects_dir: PathBuf,
    },
}

impl SessionSource {
    pub(crate) fn live(claude_projects_dir: PathBuf, harness_filter: Option<Harness>) -> Self {
        Self::Live {
            claude_projects_dir,
            harness_filter,
        }
    }

    pub(crate) fn archive(base_projects_dir: PathBuf) -> Self {
        Self::Archive { base_projects_dir }
    }

    pub(crate) fn list_rows(&self, key: SortKey, desc: bool) -> Vec<RowItem> {
        let history = self.history();
        let conversations = history.list_sessions_in_scope(self.scope(), self.harness_filter());

        let mut rows: Vec<RowItem> = conversations.into_iter().map(RowItem::from_meta).collect();
        load_missing_last_message_times(&mut rows, key);
        sort_rows_by(&mut rows, key, desc);
        rows
    }

    pub(crate) fn get_transcript_for(&self, locator: &SessionLocator) -> Result<Transcript> {
        Ok(self.history().get_transcript_for(locator)?)
    }

    fn history(&self) -> AgentHistory {
        match self {
            Self::Live {
                claude_projects_dir,
                ..
            } => AgentHistory::with_claude_projects_dir(claude_projects_dir.clone()),
            Self::Archive { base_projects_dir } => {
                AgentHistory::with_claude_projects_dir(base_projects_dir.clone())
            }
        }
    }

    fn scope(&self) -> SessionScope {
        match self {
            Self::Live { .. } => SessionScope::Live,
            Self::Archive { .. } => SessionScope::Archive,
        }
    }

    fn harness_filter(&self) -> Option<Harness> {
        match self {
            Self::Live { harness_filter, .. } => *harness_filter,
            Self::Archive { .. } => Some(Harness::Claude),
        }
    }
}
