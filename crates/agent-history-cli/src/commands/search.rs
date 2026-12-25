use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use agent_history_lib::semantic::{self, Meaning, SearchMode};
use agent_history_lib::{
    tool_output, AgentHistory, ConversationMeta, FoundBy, Harness, IndexProgress, SearchHit,
    SearchIndex, SemanticSearch,
};
use anyhow::{bail, Result};
use clap::Args;

use super::list::{activity_ms, pick, Picked, Selection};
use crate::models::{MatchSource, SearchOutput, SearchResultItem};

/// How far a search has come, for a progress line.
pub enum Progress {
    Indexing(IndexProgress),
    Embedding(IndexProgress),
    ScanningToolOutput { done: usize, total: usize },
}

/// Index hits looked at before the selection narrows them.
const INDEX_HITS: usize = 10_000;

#[derive(Debug, Args)]
pub struct SearchArgs {
    /// What to find: sessions containing every word of three or more
    /// characters, in messages, thinking and tool calls (not tool output),
    /// and, with semantic search on, sessions about it. Wrap it in double
    /// quotes for its exact words only
    pub query: String,

    /// Only sessions containing the words, even with semantic search on
    #[arg(short = 'e', long, conflicts_with = "meaning")]
    pub exact: bool,

    /// Only sessions about the query, found by meaning (needs `ah semantic on`)
    #[arg(short = 'm', long)]
    pub meaning: bool,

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

/// Searches the shared search index (ADR 0004) and, when semantic search is
/// on, the semantic index (ADR 0006), bringing both up to date first; with
/// `--tool-output`, also scans Tool call output.
pub fn execute(
    history: &AgentHistory,
    semantic: &SemanticSearch,
    harness: Option<Harness>,
    args: &SearchArgs,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<SearchOutput> {
    let query = args.query.trim();
    let meaning_on = semantic.is_on();
    if args.meaning && !meaning_on {
        bail!("Semantic search is off; turn it on with `ah semantic on`");
    }
    let mode = if args.exact {
        SearchMode::Words
    } else if args.meaning {
        SearchMode::Meaning
    } else {
        SearchMode::Both
    };
    let uses_meaning = meaning_on && mode != SearchMode::Words;
    let indexable = query
        .split_whitespace()
        .any(|word| word.chars().count() >= SearchIndex::MIN_TERM_CHARS);
    if query.is_empty() || (!indexable && !uses_meaning && !args.tool_output) {
        bail!(
            "Search words need at least {} characters (or add --tool-output)",
            SearchIndex::MIN_TERM_CHARS
        );
    }
    let selected = pick(history, harness, &args.selection);
    let by_key = by_key(&selected);

    let mut everything = history.list_sessions(None);
    everything.extend(history.list_archived_sessions(None));
    let mut hits: Vec<(SearchHit, MatchSource)> = Vec::new();
    if indexable || uses_meaning {
        let index = SearchIndex::open_for(history)?;
        index.sync(history, &everything, |done| {
            progress(Progress::Indexing(done))
        })?;
        let semantic_index = if uses_meaning {
            Some(sync_semantic(history, semantic, &everything, progress)?)
        } else {
            None
        };
        let mut embedder = match &semantic_index {
            Some(_) => Some(semantic.load_embedder()?),
            None => None,
        };
        let meaning = semantic_index
            .as_ref()
            .zip(embedder.as_mut())
            .map(|(index, embedder)| Meaning {
                index,
                embedder: embedder.as_mut(),
            });
        let keep = |harness: Harness, id: &str| by_key.contains_key(&(harness, id));
        hits.extend(
            semantic::hybrid::search(&index, meaning, query, mode, INDEX_HITS, Some(&keep))?
                .into_iter()
                .map(|hit| {
                    let source = MatchSource::from(hit.found_by);
                    (hit, source)
                }),
        );
    }
    let output = if args.tool_output {
        let found: HashSet<(Harness, &str)> = hits
            .iter()
            .map(|(hit, _)| (hit.harness, hit.id.as_str()))
            .collect();
        let rest: Vec<&ConversationMeta> = selected
            .iter()
            .map(|picked| &picked.meta)
            .filter(|meta| !found.contains(&(meta.harness, meta.id.as_str())))
            .collect();
        scan_tool_output(history, &rest, query, progress)
    } else {
        Vec::new()
    };

    let total = hits.len() + output.len();
    let mut shown = results(history, hits.into_iter().take(args.limit), &by_key);
    if shown.len() < args.limit && !output.is_empty() {
        let matches = output.into_iter().map(|hit| (hit, MatchSource::ToolOutput));
        let mut extra = results(history, matches, &by_key);
        extra.sort_by_key(|item| std::cmp::Reverse(item.updated_at));
        shown.extend(extra.into_iter().take(args.limit - shown.len()));
    }

    Ok(SearchOutput {
        query: query.to_string(),
        total,
        results: shown,
        hint: semantic_hint(semantic, mode),
    })
}

/// Sessions closest in meaning to the session `id`, from the semantic index.
pub fn similar(
    history: &AgentHistory,
    semantic: &SemanticSearch,
    harness: Option<Harness>,
    id: &str,
    limit: usize,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<SearchOutput> {
    if !semantic.is_on() {
        bail!("Semantic search is off; turn it on with `ah semantic on`");
    }
    let meta = super::find_session(history, id)?;
    let mut everything = history.list_sessions(None);
    everything.extend(history.list_archived_sessions(None));
    let index = sync_semantic(history, semantic, &everything, progress)?;
    let selected = pick(history, harness, &Selection::default());
    let by_key = by_key(&selected);
    let hits: Vec<(SearchHit, MatchSource)> =
        semantic::hybrid::meaning_hits(index.similar(meta.harness, &meta.id, INDEX_HITS)?)
            .into_iter()
            .filter(|hit| by_key.contains_key(&(hit.harness, hit.id.as_str())))
            .map(|hit| (hit, MatchSource::Meaning))
            .collect();
    Ok(SearchOutput {
        query: format!("similar to {}", super::session_title(history, &meta)),
        total: hits.len(),
        results: results(history, hits.into_iter().take(limit), &by_key),
        hint: None,
    })
}

/// Opens the semantic index and embeds new and changed Sessions. Another
/// frontend already doing so is left to it; the index answers with what it
/// has so far.
pub fn sync_semantic(
    history: &AgentHistory,
    semantic: &SemanticSearch,
    sessions: &[agent_history_lib::ConversationMeta],
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<semantic::SemanticIndex> {
    let index = semantic.open_index()?;
    let mut embedder = semantic.load_embedder()?;
    index.sync(
        history,
        sessions,
        embedder.as_mut(),
        |done| progress(Progress::Embedding(done)),
        &Default::default(),
    )?;
    Ok(index)
}

fn by_key(selected: &[Picked]) -> HashMap<(Harness, &str), &Picked> {
    selected
        .iter()
        .map(|picked| ((picked.meta.harness, picked.meta.id.as_str()), picked))
        .collect()
}

/// Only read previews for hits that need a title or a last activity time.
fn results(
    history: &AgentHistory,
    hits: impl Iterator<Item = (SearchHit, MatchSource)>,
    by_key: &HashMap<(Harness, &str), &Picked>,
) -> Vec<SearchResultItem> {
    let shown: Vec<_> = hits
        .map(|(hit, source)| {
            let picked = by_key[&(hit.harness, hit.id.as_str())];
            (hit, source, picked)
        })
        .collect();
    let metas: Vec<_> = shown.iter().map(|(_, _, picked)| &picked.meta).collect();
    let previews = history.previews(&metas);
    shown
        .into_iter()
        .zip(previews)
        .map(|((hit, source, picked), preview)| SearchResultItem {
            id: hit.id,
            harness: hit.harness,
            title: super::title_of(&picked.meta, &preview),
            path: picked.meta.path.clone(),
            project: picked.project.name(),
            updated_at: activity_ms(&picked.meta, &preview),
            archived: picked.archived,
            source,
            snippet: hit.snippet,
            matches: hit
                .matches
                .into_iter()
                .map(|range| [range.start, range.end])
                .collect(),
        })
        .collect()
}

/// Points out semantic search where it could have helped.
fn semantic_hint(semantic: &SemanticSearch, mode: SearchMode) -> Option<String> {
    (mode != SearchMode::Words && semantic.status() == agent_history_lib::SemanticStatus::Off).then(
        || {
            "Tip: `ah semantic on` also finds sessions by meaning, in Swedish and English"
                .to_string()
        },
    )
}

impl From<FoundBy> for MatchSource {
    fn from(found_by: FoundBy) -> Self {
        match found_by {
            FoundBy::Words => MatchSource::Words,
            FoundBy::Meaning => MatchSource::Meaning,
            FoundBy::Both => MatchSource::WordsAndMeaning,
        }
    }
}

/// The first Tool call output match in each of `sessions`, in their order,
/// read on every core.
fn scan_tool_output(
    history: &AgentHistory,
    sessions: &[&ConversationMeta],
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
                        .filter_map(|meta| {
                            let transcript = history.get_transcript_for(&meta.locator());
                            let done = done.fetch_add(1, Ordering::Relaxed) + 1;
                            progress(Progress::ScanningToolOutput { done, total });
                            tool_output::hit(meta, &transcript.ok()?, query)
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

    fn off(history: &AgentHistory) -> SemanticSearch {
        SemanticSearch::new(history.data_dir())
    }

    fn on(history: &AgentHistory) -> SemanticSearch {
        SemanticSearch::with_stand_in_model(history.data_dir())
    }

    fn search(query: &str) -> SearchArgs {
        SearchArgs {
            query: query.to_string(),
            exact: false,
            meaning: false,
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

        let found = execute(&history, &off(&history), None, &search(&word), &|_| {}).unwrap();

        let hit = found
            .results
            .iter()
            .find(|hit| hit.id == id)
            .expect("the session with the word is found");
        assert_eq!(hit.source, MatchSource::Words);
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
        assert!(
            execute(&history, &off(&history), None, &starred_only, &|_| {})
                .unwrap()
                .results
                .is_empty()
        );

        history.stars().set(meta.harness, &id, true).unwrap();
        let found = execute(&history, &off(&history), None, &starred_only, &|_| {}).unwrap();
        assert_eq!(
            found.results.iter().map(|hit| &hit.id).collect::<Vec<_>>(),
            [&id]
        );
        assert!(execute(
            &history,
            &off(&history),
            Some(Harness::Codex),
            &search(&word),
            &|_| {}
        )
        .unwrap()
        .results
        .iter()
        .all(|hit| hit.harness == Harness::Codex));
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
        let found = execute(&history, &off(&history), None, &with_output, &|_| {}).unwrap();
        assert!(found.results.iter().any(|hit| hit.id == meta.id));

        let short = search("ab");
        assert!(execute(&history, &off(&history), None, &short, &|_| {}).is_err());
    }

    #[test]
    fn tool_output_is_ordered_by_activity_before_limiting() {
        let home = tempfile::tempdir().unwrap();
        let roots = agent_history_lib::HistoryRoots::under_home(home.path());
        let project = roots.claude_projects.join("-work");
        std::fs::create_dir_all(&project).unwrap();
        for (id, day) in [("older", "01"), ("newer", "02")] {
            let lines = format!(
                r#"{{"type":"user","uuid":"u","message":{{"role":"user","content":"start {id}"}}}}
{{"type":"assistant","uuid":"a","message":{{"role":"assistant","content":[{{"type":"tool_use","id":"t","name":"Bash","input":{{"command":"make"}}}}]}}}}
{{"type":"user","uuid":"r","timestamp":"2026-01-{day}T01:00:00Z","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"t","content":"finished"}}]}}}}"#
            );
            std::fs::write(project.join(format!("{id}.jsonl")), lines).unwrap();
        }
        let history = AgentHistory::with_roots(roots);
        let mut args = search("finished");
        args.tool_output = true;
        args.limit = 1;
        let found = execute(&history, &off(&history), None, &args, &|_| {}).unwrap();
        assert_eq!(found.total, 2);
        assert_eq!(found.results.len(), 1);
        assert_eq!(found.results[0].id, "newer");
        assert_eq!(found.results[0].title, "start newer");
        assert_eq!(found.results[0].source, MatchSource::ToolOutput);
    }

    #[test]
    fn limits_results_but_reports_the_total() {
        let home = tempfile::tempdir().unwrap();
        let history = history(home.path());
        let mut args = search("the");
        args.limit = 1;
        let found = execute(&history, &off(&history), None, &args, &|_| {}).unwrap();
        assert_eq!(found.results.len(), 1);
        assert!(found.total > 1, "{}", found.total);
    }

    #[test]
    fn with_semantic_search_on_results_merge_words_and_meaning() {
        let home = tempfile::tempdir().unwrap();
        let history = history(home.path());
        let (id, word) = word_in_a_prompt(&history);
        let semantic = on(&history);

        let found = execute(&history, &semantic, None, &search(&word), &|_| {}).unwrap();
        let hit = found.results.iter().find(|hit| hit.id == id).unwrap();
        assert_eq!(hit.source, MatchSource::WordsAndMeaning);
        assert!(found.hint.is_none());
        assert!(semantic.index_path().exists());

        let mut exact = search(&word);
        exact.exact = true;
        let words_only = execute(&history, &semantic, None, &exact, &|_| {}).unwrap();
        assert!(words_only
            .results
            .iter()
            .all(|hit| hit.source == MatchSource::Words));

        let mut meaning = search(&word);
        meaning.meaning = true;
        let by_meaning = execute(&history, &semantic, None, &meaning, &|_| {}).unwrap();
        assert!(by_meaning
            .results
            .iter()
            .all(|hit| hit.source == MatchSource::Meaning));
    }

    #[test]
    fn meaning_search_needs_semantic_search_on_and_the_off_state_hints_at_it() {
        let home = tempfile::tempdir().unwrap();
        let history = history(home.path());
        let (_, word) = word_in_a_prompt(&history);

        let mut meaning = search(&word);
        meaning.meaning = true;
        let refused = execute(&history, &off(&history), None, &meaning, &|_| {});
        assert!(refused.unwrap_err().to_string().contains("ah semantic on"));

        let found = execute(&history, &off(&history), None, &search(&word), &|_| {}).unwrap();
        assert_eq!(
            found.hint.is_some(),
            SemanticSearch::AVAILABLE,
            "the tip shows only where semantic search could run"
        );
    }

    #[test]
    fn similar_lists_other_sessions_by_meaning() {
        let home = tempfile::tempdir().unwrap();
        let history = history(home.path());
        let (id, _) = word_in_a_prompt(&history);

        let found = similar(&history, &on(&history), None, &id, 5, &|_| {}).unwrap();

        assert!(!found.results.is_empty());
        assert!(found.results.len() <= 5);
        assert!(found.results.iter().all(|hit| hit.id != id));
        assert!(found.query.starts_with("similar to "));
        assert!(similar(&history, &off(&history), None, &id, 5, &|_| {}).is_err());
    }
}
