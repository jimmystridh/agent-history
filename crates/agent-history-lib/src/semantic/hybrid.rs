//! Merges keyword and semantic results into one ranking with reciprocal rank
//! fusion: each list contributes `1 / (K + rank)` per Session, so a Session
//! found by both lists ranks highest and neither list's scores need to be
//! comparable.

use std::collections::HashMap;

use super::embedder::Embedder;
use super::index::{SemanticHit, SemanticIndex};
use crate::error::Result;
use crate::harness::Harness;
use crate::search::{FoundBy, SearchHit, SearchIndex};

/// The usual RRF constant; it keeps the top few ranks from dominating.
const K: f32 = 60.0;

/// Which searches a query runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchMode {
    /// Words and meaning, merged; words only when the query is quoted or
    /// semantic search is off.
    #[default]
    Both,
    Words,
    Meaning,
}

/// The semantic half of a search, when semantic search is on.
pub struct Meaning<'a> {
    pub index: &'a SemanticIndex,
    pub embedder: &'a mut dyn Embedder,
}

/// Accepts the Sessions a search may return, by Harness and id.
pub type Keep<'a> = &'a dyn Fn(Harness, &str) -> bool;

/// Keyword hits looked at when a filter narrows them afterwards.
const FILTERED_WORD_HITS: usize = 10_000;

/// Runs the searches `mode` asks for and merges them, best first. With
/// `keep`, only Sessions it accepts are returned.
pub fn search(
    words: &SearchIndex,
    meaning: Option<Meaning<'_>>,
    query: &str,
    mode: SearchMode,
    limit: usize,
    keep: Option<Keep<'_>>,
) -> Result<Vec<SearchHit>> {
    let accept_all = |_: Harness, _: &str| true;
    let filter: Keep<'_> = keep.unwrap_or(&accept_all);
    let exact = wants_exact_words(query);
    let query = if exact {
        query.trim().trim_matches('"')
    } else {
        query.trim()
    };
    let word_hits = if mode == SearchMode::Meaning {
        Vec::new()
    } else {
        let candidates = if keep.is_some() {
            FILTERED_WORD_HITS
        } else {
            limit
        };
        let mut hits = words.search(query, candidates)?;
        hits.retain(|hit| filter(hit.harness, &hit.id));
        hits.truncate(limit);
        hits
    };
    let meaning_hits = match meaning {
        Some(meaning) if mode != SearchMode::Words && !exact => {
            meaning
                .index
                .search_where(meaning.embedder, query, limit, filter)?
        }
        _ => Vec::new(),
    };
    Ok(fuse(word_hits, meaning_hits, limit))
}

/// A query wrapped in double quotes asks for its exact words only, and so
/// does a Session id: meaning has nothing to add to one.
pub fn wants_exact_words(query: &str) -> bool {
    let query = query.trim();
    let quoted = query.len() >= 2 && query.starts_with('"') && query.ends_with('"');
    quoted || crate::search::looks_like_session_id(query)
}

pub fn fuse(words: Vec<SearchHit>, meaning: Vec<SemanticHit>, limit: usize) -> Vec<SearchHit> {
    let mut ranked: HashMap<(Harness, String), (f32, SearchHit)> = HashMap::new();
    for (rank, hit) in words.into_iter().enumerate() {
        ranked.insert(
            (hit.harness, hit.id.clone()),
            (1.0 / (K + rank as f32 + 1.0), hit),
        );
    }
    for (rank, hit) in meaning.into_iter().enumerate() {
        let score = 1.0 / (K + rank as f32 + 1.0);
        ranked
            .entry((hit.harness, hit.id.clone()))
            .and_modify(|(total, found)| {
                *total += score;
                found.found_by = FoundBy::Both;
            })
            .or_insert_with(|| {
                (
                    score,
                    SearchHit {
                        harness: hit.harness,
                        id: hit.id,
                        snippet: hit.passage,
                        matches: Vec::new(),
                        found_by: FoundBy::Meaning,
                    },
                )
            });
    }
    let mut hits: Vec<(f32, SearchHit)> = ranked.into_values().collect();
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    hits.into_iter().take(limit).map(|(_, hit)| hit).collect()
}

/// Semantic hits shown on their own, as when finding similar Sessions.
pub fn meaning_hits(meaning: Vec<SemanticHit>) -> Vec<SearchHit> {
    fuse(Vec::new(), meaning, usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(id: &str) -> SearchHit {
        SearchHit {
            harness: Harness::Claude,
            id: id.into(),
            snippet: format!("words of {id}"),
            matches: std::iter::once(0..5).collect(),
            found_by: FoundBy::Words,
        }
    }

    fn meaning(id: &str) -> SemanticHit {
        SemanticHit {
            harness: Harness::Claude,
            id: id.into(),
            passage: format!("passage of {id}"),
            score: 0.8,
        }
    }

    #[test]
    fn a_session_found_by_both_ranks_first_and_keeps_its_word_snippet() {
        let fused = fuse(
            vec![word("a"), word("b")],
            vec![meaning("c"), meaning("b")],
            10,
        );

        let ids: Vec<&str> = fused.iter().map(|hit| hit.id.as_str()).collect();
        assert_eq!(ids[0], "b");
        assert_eq!(fused[0].found_by, FoundBy::Both);
        assert_eq!(fused[0].snippet, "words of b");
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn meaning_only_hits_show_their_passage_without_highlights() {
        let fused = fuse(Vec::new(), vec![meaning("c")], 10);

        assert_eq!(fused[0].found_by, FoundBy::Meaning);
        assert_eq!(fused[0].snippet, "passage of c");
        assert!(fused[0].matches.is_empty());
    }

    #[test]
    fn equal_ranks_alternate_between_the_lists_and_respect_the_limit() {
        let fused = fuse(
            vec![word("a"), word("b")],
            vec![meaning("c"), meaning("d")],
            3,
        );

        assert_eq!(fused.len(), 3);
        assert!(fused[..2].iter().any(|hit| hit.id == "a"));
        assert!(fused[..2].iter().any(|hit| hit.id == "c"));
    }

    #[test]
    fn quoted_queries_search_words_only_without_their_quotes() {
        let home = tempfile::tempdir().unwrap();
        let history = crate::AgentHistory::with_roots(
            crate::fixtures::build_fixture_home(home.path(), 1_765_000_000_000).unwrap(),
        );
        let sessions = history.list_sessions(None);
        let words = SearchIndex::open(&home.path().join("search.sqlite")).unwrap();
        words.sync(&history, &sessions, |_| {}).unwrap();
        let semantic = SemanticIndex::open(&home.path().join("semantic.sqlite")).unwrap();
        let mut embedder = crate::semantic::WordHashEmbedder;
        semantic
            .sync(
                &history,
                &sessions,
                &mut embedder,
                |_| {},
                &Default::default(),
            )
            .unwrap();
        let prompt = history
            .get_transcript_for(&sessions[0].locator())
            .unwrap()
            .first_user_text()
            .unwrap()
            .split_whitespace()
            .find(|word| word.len() > 4)
            .unwrap()
            .to_string();

        let quoted = search(
            &words,
            Some(Meaning {
                index: &semantic,
                embedder: &mut embedder,
            }),
            &format!("\"{prompt}\""),
            SearchMode::Both,
            20,
            None,
        )
        .unwrap();
        let merged = search(
            &words,
            Some(Meaning {
                index: &semantic,
                embedder: &mut embedder,
            }),
            &prompt,
            SearchMode::Both,
            20,
            None,
        )
        .unwrap();

        assert!(!quoted.is_empty());
        assert!(quoted.iter().all(|hit| hit.found_by == FoundBy::Words));
        assert!(merged.iter().any(|hit| hit.found_by != FoundBy::Words));
    }

    #[test]
    fn quoted_queries_want_exact_words() {
        assert!(wants_exact_words("\"file watcher\""));
        assert!(!wants_exact_words("file watcher"));
        assert!(!wants_exact_words("\""));
        assert!(wants_exact_words("5f0c3a1e-8d2b"), "a session id");
    }
}
