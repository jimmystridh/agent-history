use agent_history_lib::{archive_root_dir, AgentHistory, ChatReader, Harness, Message};
use anyhow::Result;
use std::path::{Path, PathBuf};

use crate::rows::{sort_rows_by, RowItem, SortKey};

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
        let conversations = match self {
            Self::Live {
                claude_projects_dir,
                harness_filter,
            } => {
                let history = AgentHistory::with_claude_projects_dir(claude_projects_dir.clone());
                history.list_sessions(*harness_filter)
            }
            Self::Archive { base_projects_dir } => {
                let archive_dir = archive_root_dir(base_projects_dir);
                let reader = ChatReader::with_projects_dir(archive_dir);
                reader.list_conversations().unwrap_or_default()
            }
        };

        let mut rows: Vec<RowItem> = conversations.into_iter().map(RowItem::from_meta).collect();
        sort_rows_by(&mut rows, key, desc);
        rows
    }

    pub(crate) fn get_messages_for(
        &self,
        harness: Harness,
        is_mission: bool,
        id: &str,
        file_path: &Path,
    ) -> Result<Vec<Message>> {
        let history = match self {
            Self::Live {
                claude_projects_dir,
                ..
            } => AgentHistory::with_claude_projects_dir(claude_projects_dir.clone()),
            Self::Archive { base_projects_dir } => {
                let archive_dir = archive_root_dir(base_projects_dir);
                AgentHistory::with_claude_projects_dir(archive_dir)
            }
        };

        Ok(history.get_messages_for(harness, is_mission, id, file_path)?)
    }
}
