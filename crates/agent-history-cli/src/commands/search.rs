use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use agent_history_lib::{
    tool_output, AgentHistory, Harness, IndexProgress, SearchHit, SearchIndex,
};
use anyhow::{bail, Result};
use clap::Args;

use super::list::{select, Listed, Selection};
use crate::models::{MatchSource, SearchOutput, SearchResultItem};

/// How far a search has come, for a progress line.
pub enum Progress {
    Indexing(IndexProgress),
    ScanningToolOutput { done: usize, total: usize },
}

/// Index hits looked at before the selection narrows them.
const INDEX_HITS: usize = 10_000;

#[derive(Debug, Args)]
pub struct SearchArgs {
    /// What to find: sessions containing every word of three or more
    /// characters, in messages, thinking and tool calls (not tool output)
    pub query: String,

    #[command(flatten)]
    pub selection: Selection,

    /// Also look for the whole query in tool output (command results, file
    /// contents); reads every selected session, so it is slower
    #[arg(short = 'o', long)]
    pub tool_output: bool,

    /// Show at most this many results
    #[arg(short = 'n', long, default_value_t = 50)]
    pub limit: usize,
}

/// Searches the shared search index (ADR 0004), bringing it up to date
/// first; with `--tool-output`, also scans Tool call output.
pub fn execute(
    history: &AgentHistory,
    harness: Option<Harness>,
    args: &SearchArgs,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<SearchOutput> {
    let query = args.query.trim();
    let indexable = query
        .split_whitespace()
        .any(|word| word.chars().count() >= SearchIndex::MIN_TERM_CHARS);
    if !indexable && !(args.tool_output && !query.is_empty()) {
        bail!(
            "Search words need at least {} characters (or add --tool-output)",
            SearchIndex::MIN_TERM_CHARS
        );
    }
    let selected = select(history, harness, &args.selection);
    let by_key: HashMap<(Harness, &str), &Listed> = selected
        .iter()
        .map(|listed| ((listed.meta.harness, listed.meta.id.as_str()), listed))
        .collect();

    let mut hits: Vec<(SearchHit, MatchSource)> = Vec::new();
    if indexable {
        let index = SearchIndex::open_for(history)?;
        let mut everything = history.list_sessions(None);
        everything.extend(history.list_archived_sessions(None));
        index.sync(history, &everything, |done| {
            progress(Progress::Indexing(done))
        })?;
        hits.extend(
            index
                .search(query, INDEX_HITS)?
                .into_iter()
                .filter(|hit| by_key.contains_key(&(hit.harness, hit.id.as_str())))
                .map(|hit| (hit, MatchSource::Index)),
        );
    }
    if args.tool_output {
        let found: HashSet<(Harness, String)> = hits
            .iter()
            .map(|(hit, _)| (hit.harness, hit.id.clone()))
            .collect();
        let mut rest: Vec<&Listed> = selected
            .iter()
            .filter(|listed| !found.contains(&(listed.meta.harness, listed.meta.id.clone())))
            .collect();
        rest.sort_by_key(|listed| std::cmp::Reverse(listed.activity_ms()));
        hits.extend(
            scan_tool_output(history, &rest, query, progress)
                .into_iter()
                .map(|hit| (hit, MatchSource::ToolOutput)),
        );
    }

    let total = hits.len();
    let results = hits
        .into_iter()
        .take(args.limit)
        .map(|(hit, source)| {
            let listed = by_key[&(hit.harness, hit.id.as_str())];
            SearchResultItem {
                id: hit.id,
                harness: hit.harness,
                title: super::title_of(&listed.meta, &listed.preview),
                path: listed.meta.path.clone(),
                project: listed.project.name(),
                updated_at: listed.activity_ms(),
                archived: listed.archived,
                source,
                snippet: hit.snippet,
                matches: hit
                    .matches
                    .into_iter()
                    .map(|range| [range.start, range.end])
                    .collect(),
            }
        })
        .collect();
    Ok(SearchOutput {
        query: query.to_string(),
        total,
        results,
    })
}

/// The first Tool call output match in each of `sessions`, in their order,
/// read on every core.
fn scan_tool_output(
    history: &AgentHistory,
    sessions: &[&Listed],
    query: &str,
    progress: &(dyn Fn(Progress) + Sync),
) -> Vec<SearchHit> {
    let total = sessions.len();
    let done = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let chunk = sessions.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let workers: Vec<_> = sessions
            .chunks(chunk)
            .map(|chunk| {
                let done = &done;
                scope.spawn(move || {
                    chunk
                        .iter()
                        .filter_map(|listed| {
                            let transcript = history.get_transcript_for(&listed.meta.locator());
                            let done = done.fetch_add(1, Ordering::Relaxed) + 1;
                            progress(Progress::ScanningToolOutput { done, total });
                            tool_output::hit(&listed.meta, &transcript.ok()?, query)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("tool output scan"))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use agent_history_lib::fixtures::build_fixture_home;
    use agent_history_lib::{Part, Role};

    use super::*;

    fn history(home: &std::path::Path) -> AgentHistory {
        AgentHistory::with_roots(build_fixture_home(home, 1_790_000_000_000).unwrap())
    }

    fn search(query: &str) -> SearchArgs {
        SearchArgs {
            query: query.to_string(),
            selection: Selection::default(),
            tool_output: false,
            limit: 50,
        }
    }

    /// A word from the first user message of a Claude Code fixture.
    fn word_in_a_prompt(history: &AgentHistory) -> (String, String) {
        let meta = history.list_sessions(Some(Harness::Claude))[0].clone();
        let transcript = history.get_transcript_for(&meta.locator()).unwrap();
        let text = transcript
            .turns
            .iter()
            .filter(|turn| turn.role == Role::User)
            .flat_map(|turn| &turn.parts)
            .find_map(|part| match part {
                Part::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .unwrap();
        let word = text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| word.chars().count() >= 6)
            .max_by_key(|word| word.len())
            .unwrap()
            .to_string();
        (meta.id, word)
    }

    #[test]
    fn finds_sessions_through_the_index() {
        let home = tempfile::tempdir().unwrap();
        let history = history(home.path());
        let (id, word) = word_in_a_prompt(&history);

        let found = execute(&history, None, &search(&word), &|_| {}).unwrap();

        let hit = found
            .results
            .iter()
            .find(|hit| hit.id == id)
            .expect("the session with the word is found");
        assert_eq!(hit.source, MatchSource::Index);
        let [start, end] = hit.matches[0];
        assert!(hit.snippet[start..end].eq_ignore_ascii_case(&word));
        assert!(history.data_dir().join("search.sqlite").exists());
    }

    #[test]
    fn the_selection_narrows_results() {
        let home = tempfile::tempdir().unwrap();
        let history = history(home.path());
        let (id, word) = word_in_a_prompt(&history);
        let meta = history.find_by_id(&id).unwrap();

        let mut starred_only = search(&word);
        starred_only.selection.starred = true;
        assert!(execute(&history, None, &starred_only, &|_| {})
            .unwrap()
            .results
            .is_empty());

        history.stars().set(meta.harness, &id, true).unwrap();
        let found = execute(&history, None, &starred_only, &|_| {}).unwrap();
        assert_eq!(
            found.results.iter().map(|hit| &hit.id).collect::<Vec<_>>(),
            [&id]
        );
        assert!(
            execute(&history, Some(Harness::Codex), &search(&word), &|_| {})
                .unwrap()
                .results
                .iter()
                .all(|hit| hit.harness == Harness::Codex)
        );
    }

    #[test]
    fn tool_output_is_searched_only_when_asked() {
        let home = tempfile::tempdir().unwrap();
        let history = history(home.path());
        let (meta, output) = history
            .list_sessions(None)
            .into_iter()
            .find_map(|meta| {
                let transcript = history.get_transcript_for(&meta.locator()).ok()?;
                let output = transcript
                    .tool_calls()
                    .filter_map(|call| call.output.clone())
                    .find(|output| output.len() > 20)?;
                Some((meta, output))
            })
            .expect("a fixture with tool output");
        let phrase: String = output.trim().chars().take(12).collect();

        let mut with_output = search(&phrase);
        with_output.tool_output = true;
        let found = execute(&history, None, &with_output, &|_| {}).unwrap();
        assert!(found.results.iter().any(|hit| hit.id == meta.id));

        let short = search("ab");
        assert!(execute(&history, None, &short, &|_| {}).is_err());
    }

    #[test]
    fn limits_results_but_reports_the_total() {
        let home = tempfile::tempdir().unwrap();
        let history = history(home.path());
        let mut args = search("the");
        args.limit = 1;
        let found = execute(&history, None, &args, &|_| {}).unwrap();
        assert_eq!(found.results.len(), 1);
        assert!(found.total > 1, "{}", found.total);
    }
}
