use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver};
use std::thread;

use agent_history_lib::semantic::SemanticHandles;
use agent_history_lib::{AgentHistory, Harness, SearchIndex};

use crate::rows::{load_missing_last_message_times, sort_rows_by, RowItem, SortKey};
use crate::session_source::SessionSource;
use crate::text_search::CaseInsensitiveQuery;

const INDEXED_RESULTS: usize = 100_000;
/// Sessions semantic search adds to a list search: the closest few, above
/// the model's relevance floor.
const MEANING_RESULTS: usize = 30;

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
    semantic: Option<SemanticHandles>,
    all_rows: Vec<RowItem>,
    key: SortKey,
    desc: bool,
) -> Receiver<WorkerResult<Vec<RowItem>>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let matches = indexed_matches(&source, query.text()).map(|mut matches| {
            matches.extend(meaning_matches(semantic.as_ref(), query.text()));
            matches
        });
        let wanted_id = query.text().trim().to_lowercase();
        let by_id = agent_history_lib::looks_like_session_id(&wanted_id);
        let (mut results, rest): (Vec<RowItem>, Vec<RowItem>) = all_rows
            .into_iter()
            .partition(|row| by_id && row.id.to_lowercase().contains(&wanted_id));
        results.extend(match matches {
            Some(matches) => rest
                .into_iter()
                .filter(|row| matches.contains(&(row.harness, row.id.clone())))
                .collect(),
            None => scan(&source, &query, rest),
        });
        load_missing_last_message_times(&mut results, key);
        sort_rows_by(&mut results, key, desc);
        let _ = tx.send(WorkerResult {
            generation,
            value: results,
        });
    });
    rx
}

/// Sessions the search index matches for `query`, after bringing the index
/// up to date; `None` when the index can't answer (a query shorter than its
/// three-character terms, or no index yet, which this starts building).
fn indexed_matches(source: &SessionSource, query: &str) -> Option<HashSet<(Harness, String)>> {
    let longest_term = query
        .split_whitespace()
        .map(|term| term.chars().count())
        .max()?;
    if longest_term < SearchIndex::MIN_TERM_CHARS {
        return None;
    }
    let history = source.history();
    let index = SearchIndex::open_for(&history).ok()?;
    let sessions = indexed_sessions(&history);
    if index.is_empty().ok()? {
        thread::spawn(move || {
            let _ = index.sync(&history, &sessions, |_| {});
        });
        return None;
    }
    index.sync(&history, &sessions, |_| {}).ok()?;
    let hits = index.search(query, INDEXED_RESULTS).ok()?;
    Some(hits.into_iter().map(|hit| (hit.harness, hit.id)).collect())
}

/// Sessions close in meaning to `query`, when semantic search is on. A
/// quoted query asks for its exact words only.
fn meaning_matches(semantic: Option<&SemanticHandles>, query: &str) -> Vec<(Harness, String)> {
    let Some(handles) = semantic else {
        return Vec::new();
    };
    if agent_history_lib::semantic::hybrid::wants_exact_words(query) {
        return Vec::new();
    }
    let mut embedder = handles.embedder.clone();
    handles
        .index
        .search(&mut embedder, query, MEANING_RESULTS)
        .unwrap_or_default()
        .into_iter()
        .map(|hit| (hit.harness, hit.id))
        .collect()
}

/// The index covers live and archived Sessions alike, whichever list the
/// TUI shows, so the TUI and the desktop app never drop each other's rows.
fn indexed_sessions(history: &AgentHistory) -> Vec<agent_history_lib::ConversationMeta> {
    let mut sessions = history.list_sessions(None);
    sessions.extend(history.list_archived_sessions(None));
    sessions
}

/// Reads every Session, tool output included: for short queries and
/// before the index exists.
fn scan(
    source: &SessionSource,
    query: &CaseInsensitiveQuery,
    all_rows: Vec<RowItem>,
) -> Vec<RowItem> {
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
    results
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

    fn claude_session(dir: &std::path::Path, id: &str, text: &str, tool_output: &str) {
        let lines = [
            format!("{{\"type\":\"user\",\"uuid\":\"{id}-1\",\"timestamp\":\"2026-03-01T10:00:00Z\",\"message\":{{\"role\":\"user\",\"content\":\"{text}\"}}}}"),
            format!("{{\"type\":\"assistant\",\"uuid\":\"{id}-2\",\"timestamp\":\"2026-03-01T10:00:01Z\",\"message\":{{\"id\":\"m-{id}\",\"role\":\"assistant\",\"content\":[{{\"type\":\"tool_use\",\"id\":\"t-{id}\",\"name\":\"Bash\",\"input\":{{\"command\":\"ls\"}}}}]}}}}"),
            format!("{{\"type\":\"user\",\"uuid\":\"{id}-3\",\"timestamp\":\"2026-03-01T10:00:02Z\",\"message\":{{\"role\":\"user\",\"content\":[{{\"type\":\"tool_result\",\"tool_use_id\":\"t-{id}\",\"content\":\"{tool_output}\"}}]}}}}"),
        ];
        fs::write(dir.join(format!("{id}.jsonl")), lines.join("\n") + "\n").expect("write session");
    }

    #[test]
    fn list_search_finds_a_session_by_a_piece_of_its_id() {
        let home = TempDir::new().expect("create temp dir");
        let roots = agent_history_lib::HistoryRoots::under_home(home.path());
        let project = roots.claude_projects.join("-repo");
        fs::create_dir_all(&project).expect("create project dir");
        let wanted = "5f0c3a1e-8d2b-4c7a-9e11-0a7d2f6b4c01";
        claude_session(&project, wanted, "fix the parser", "nothing");
        claude_session(
            &project,
            "7a9e2b44-1111-4222-8333-944455556666",
            "other",
            "nothing",
        );
        let source = SessionSource::live(roots, None);
        let rows = source.list_rows(SortKey::Created, true);
        let search = |query: &str| -> Vec<String> {
            spawn_list_search_worker(
                1,
                source.clone(),
                CaseInsensitiveQuery::new(query),
                None,
                rows.clone(),
                SortKey::Created,
                true,
            )
            .recv_timeout(Duration::from_secs(10))
            .expect("worker result")
            .value
            .into_iter()
            .map(|row| row.id)
            .collect()
        };

        assert_eq!(search("9E11-0A7D"), [wanted], "before the index exists");
        let history = source.history();
        SearchIndex::open_for(&history)
            .expect("open index")
            .sync(&history, &history.list_sessions(None), |_| {})
            .expect("build index");
        assert_eq!(search("9e11-0a7d"), [wanted], "and once it does");
    }

    #[test]
    fn list_search_uses_the_index_once_it_exists() {
        let home = TempDir::new().expect("create temp dir");
        let roots = agent_history_lib::HistoryRoots::under_home(home.path());
        let project = roots.claude_projects.join("-repo");
        fs::create_dir_all(&project).expect("create project dir");
        claude_session(&project, "in-prose", "fix the zebracorn parser", "nothing");
        claude_session(&project, "in-output", "list files", "zebracorn.txt");
        let source = SessionSource::live(roots, None);
        let rows = source.list_rows(SortKey::Created, true);
        let search = |query: &str| {
            let rx = spawn_list_search_worker(
                1,
                source.clone(),
                CaseInsensitiveQuery::new(query),
                None,
                rows.clone(),
                SortKey::Created,
                true,
            );
            let mut ids: Vec<String> = rx
                .recv_timeout(Duration::from_secs(10))
                .expect("worker result")
                .value
                .into_iter()
                .map(|row| row.id)
                .collect();
            ids.sort();
            ids
        };

        assert_eq!(
            search("zebracorn"),
            ["in-output", "in-prose"],
            "before the index exists, every session is scanned"
        );
        let history = source.history();
        let index = SearchIndex::open_for(&history).expect("open index");
        index
            .sync(&history, &history.list_sessions(None), |_| {})
            .expect("build index");
        assert_eq!(
            search("zebracorn"),
            ["in-prose"],
            "the index leaves tool output out"
        );
        assert_eq!(
            search("ze"),
            ["in-output", "in-prose"],
            "short queries still scan"
        );
    }

    #[test]
    fn list_search_adds_sessions_close_in_meaning_when_semantic_search_is_on() {
        use agent_history_lib::semantic::{SharedEmbedder, WordHashEmbedder};
        use agent_history_lib::SemanticSearch;

        let home = TempDir::new().expect("create temp dir");
        let roots = agent_history_lib::HistoryRoots::under_home(home.path());
        let project = roots.claude_projects.join("-repo");
        fs::create_dir_all(&project).expect("create project dir");
        claude_session(&project, "zebra", "fix the zebracorn parser", "nothing");
        claude_session(&project, "other", "list files", "nothing");
        let source = SessionSource::live(roots, None);
        let rows = source.list_rows(SortKey::Created, true);
        let history = source.history();
        SearchIndex::open_for(&history)
            .expect("open index")
            .sync(&history, &history.list_sessions(None), |_| {})
            .expect("build index");
        let semantic = SemanticSearch::with_stand_in_model(history.data_dir());
        let handles = SemanticHandles {
            index: std::sync::Arc::new(semantic.open_index().expect("semantic index")),
            embedder: SharedEmbedder::new(Box::new(WordHashEmbedder)),
        };
        handles
            .index
            .sync(
                &history,
                &history.list_sessions(None),
                &mut handles.embedder.clone(),
                |_| {},
                &Default::default(),
            )
            .expect("embed");
        let search = |query: &str, semantic: Option<SemanticHandles>| -> Vec<String> {
            spawn_list_search_worker(
                1,
                source.clone(),
                CaseInsensitiveQuery::new(query),
                semantic,
                rows.clone(),
                SortKey::Created,
                true,
            )
            .recv_timeout(Duration::from_secs(10))
            .expect("worker result")
            .value
            .into_iter()
            .map(|row| row.id)
            .collect()
        };

        assert!(
            search("zebracorn unicorn", None).is_empty(),
            "no session has both words"
        );
        assert_eq!(
            search("zebracorn unicorn", Some(handles.clone())),
            ["zebra"]
        );
        assert!(
            search("\"zebracorn unicorn\"", Some(handles)).is_empty(),
            "a quoted query wants its exact words"
        );
    }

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
