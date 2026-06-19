use agent_history_lib::{archive_root_dir, AgentHistory, ChatReader, Harness};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::thread;

use crate::rows::{sort_rows_by, RowItem, SortKey};
use crate::text_search::CaseInsensitiveQuery;

pub(crate) struct WorkerResult<T> {
    pub(crate) generation: u64,
    pub(crate) value: T,
}

pub(crate) fn spawn_sort_worker(
    generation: u64,
    mut rows: Vec<RowItem>,
    key: SortKey,
    desc: bool,
) -> Receiver<WorkerResult<Vec<RowItem>>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        sort_rows_by(&mut rows, key, desc);
        let _ = tx.send(WorkerResult {
            generation,
            value: rows,
        });
    });
    rx
}

pub(crate) fn spawn_list_search_worker(
    generation: u64,
    query: CaseInsensitiveQuery,
    all_rows: Vec<RowItem>,
    key: SortKey,
    desc: bool,
) -> Receiver<WorkerResult<Vec<RowItem>>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let history = AgentHistory::new();
        let mut results: Vec<RowItem> = Vec::new();
        for row in all_rows {
            let path = PathBuf::from(&row.file_path);
            if let Ok(messages) =
                history.get_messages_for(row.harness, row.is_mission, &row.id, &path)
            {
                if messages
                    .iter()
                    .any(|message| query.matches(&message.content))
                {
                    results.push(row);
                }
            }
        }
        sort_rows_by(&mut results, key, desc);
        let _ = tx.send(WorkerResult {
            generation,
            value: results,
        });
    });
    rx
}

pub(crate) fn spawn_full_refresh_worker(
    generation: u64,
    viewing_archive: bool,
    base_projects_dir: PathBuf,
    harness_filter: Option<Harness>,
    key: SortKey,
    desc: bool,
) -> Receiver<WorkerResult<Vec<RowItem>>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let conversations = if viewing_archive {
            let archive_dir = archive_root_dir(&base_projects_dir);
            let reader = ChatReader::with_projects_dir(archive_dir);
            reader.list_conversations().unwrap_or_default()
        } else {
            let history = AgentHistory::new();
            history.list_sessions(harness_filter)
        };
        let mut rows: Vec<RowItem> = conversations.into_iter().map(RowItem::from_meta).collect();
        sort_rows_by(&mut rows, key, desc);
        let _ = tx.send(WorkerResult {
            generation,
            value: rows,
        });
    });
    rx
}
