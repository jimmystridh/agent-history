use std::sync::mpsc::{self, Receiver};
use std::thread;

use crate::rows::{load_missing_last_message_times, sort_rows_by, RowItem, SortKey};
use crate::session_source::SessionSource;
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
        load_missing_last_message_times(&mut rows, key);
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
    source: SessionSource,
    query: CaseInsensitiveQuery,
    all_rows: Vec<RowItem>,
    key: SortKey,
    desc: bool,
) -> Receiver<WorkerResult<Vec<RowItem>>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut results: Vec<RowItem> = Vec::new();
        for row in all_rows {
            if let Ok(transcript) = source.get_transcript_for(&row.locator()) {
                let outputs = transcript
                    .tool_calls()
                    .filter_map(|call| call.output.as_deref());
                if transcript
                    .searchable_text()
                    .chain(outputs)
                    .any(|text| query.matches(text))
                {
                    results.push(row);
                }
            }
        }
        load_missing_last_message_times(&mut results, key);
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
    source: SessionSource,
    key: SortKey,
    desc: bool,
) -> Receiver<WorkerResult<Vec<RowItem>>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let rows = source.list_rows(key, desc);
        let _ = tx.send(WorkerResult {
            generation,
            value: rows,
        });
    });
    rx
}

#[cfg(test)]
mod tests {
    use agent_history_lib::Harness;
    use std::fs;
    use std::time::Duration;
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn full_refresh_worker_uses_explicit_claude_source() {
        let temp_dir = TempDir::new().expect("create temp dir");
        let project_dir = temp_dir.path().join("project-a");
        fs::create_dir_all(&project_dir).expect("create project dir");
        fs::write(
            project_dir.join("explicit-session.jsonl"),
            "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hello\"}}\n",
        )
        .expect("write session");

        let roots = agent_history_lib::HistoryRoots {
            claude_projects: temp_dir.path().to_path_buf(),
            ..agent_history_lib::HistoryRoots::under_home(temp_dir.path())
        };
        let source = SessionSource::live(roots, Some(Harness::Claude));
        let rx = spawn_full_refresh_worker(7, source, SortKey::Created, true);
        let result = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker result");

        assert_eq!(result.generation, 7);
        assert_eq!(result.value.len(), 1);
        assert_eq!(result.value[0].id, "explicit-session");
    }
}
