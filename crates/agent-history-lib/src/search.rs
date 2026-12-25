//! Global search over every Session, backed by a SQLite FTS5 index with the
//! trigram tokenizer, so any substring of three or more characters matches.
//!
//! The index holds what people search for: prose, thinking, notices, and Tool
//! call targets and edits, but not Tool call output (ADR 0004). A Child
//! Session's text is indexed under its parent. Sessions are re-indexed only
//! when their file (or OpenCode's update time) changes.

use rusqlite::{params, Connection, TransactionBehavior};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::ops::Range;
use std::path::Path;
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use crate::error::Result;
use crate::harness::Harness;
use crate::reader::ConversationMeta;
use crate::session::SessionLocator;
use crate::transcript::Transcript;
use crate::unified::AgentHistory;

const SCHEMA_VERSION: i64 = 2;
/// Longest stretch of one text indexed: whole files written by a Tool call
/// would otherwise dominate the index.
const MAX_PIECE_BYTES: usize = 8 * 1024;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MATCH_START: char = '\u{E000}';
const MATCH_END: char = '\u{E001}';

pub struct SearchIndex {
    conn: Mutex<Connection>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub harness: Harness,
    pub id: String,
    /// A short excerpt around the first match.
    pub snippet: String,
    /// Byte ranges of the matched text within `snippet`.
    pub matches: Vec<Range<usize>>,
    pub found_by: FoundBy,
}

/// Which search found a hit: its words, its meaning (ADR 0006), or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FoundBy {
    #[default]
    Words,
    Meaning,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IndexProgress {
    pub done: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyncStats {
    pub indexed: usize,
    pub unchanged: usize,
    pub removed: usize,
}

impl SearchIndex {
    /// Shortest search term the trigram index can answer.
    pub const MIN_TERM_CHARS: usize = 3;

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        // The TUI and the desktop app may sync the same index at once.
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version != SCHEMA_VERSION {
            conn.execute_batch(
                "DROP TABLE IF EXISTS sessions;
                 DROP TABLE IF EXISTS session_text;",
            )?;
        }
        conn.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS sessions (
                 doc INTEGER PRIMARY KEY, key TEXT NOT NULL UNIQUE,
                 harness TEXT NOT NULL, id TEXT NOT NULL, stamp TEXT NOT NULL);
             CREATE VIRTUAL TABLE IF NOT EXISTS session_text
                 USING fts5(body, tokenize = 'trigram');
             PRAGMA user_version = {SCHEMA_VERSION};"
        ))?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// The index in agent-history's data directory.
    pub fn open_for(history: &AgentHistory) -> Result<Self> {
        Self::open(&history.data_dir().join("search.sqlite"))
    }

    /// Brings the index in line with `sessions`: indexes new and changed ones,
    /// drops ones that no longer exist. Parsing runs on every core.
    pub fn sync(
        &self,
        history: &AgentHistory,
        sessions: &[ConversationMeta],
        mut progress: impl FnMut(IndexProgress),
    ) -> Result<SyncStats> {
        let known = self.stamps()?;
        let current: HashMap<String, (&ConversationMeta, String)> = sessions
            .iter()
            .map(|meta| (key(meta.harness, &meta.id), (meta, stamp(history, meta))))
            .collect();
        let stale: Vec<(&String, &ConversationMeta, &String)> = current
            .iter()
            .filter(|(key, (_, stamp))| known.get(*key) != Some(stamp))
            .map(|(key, (meta, stamp))| (key, *meta, stamp))
            .collect();
        let removed: Vec<&String> = known
            .keys()
            .filter(|key| !current.contains_key(*key))
            .collect();

        let total = stale.len();
        progress(IndexProgress { done: 0, total });
        let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
        let (sender, receiver) =
            mpsc::sync_channel::<(&String, &ConversationMeta, &String, String)>(64);
        let next = std::sync::atomic::AtomicUsize::new(0);

        std::thread::scope(|scope| -> Result<()> {
            for _ in 0..workers {
                let sender = sender.clone();
                let (stale, next) = (&stale, &next);
                scope.spawn(move || loop {
                    let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((key, meta, stamp)) = stale.get(index) else {
                        break;
                    };
                    let body = session_body(history, meta);
                    if sender.send((key, meta, stamp, body)).is_err() {
                        break;
                    }
                });
            }
            drop(sender);

            let mut conn = self.conn.lock().expect("search index");
            let mut tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for key in &removed {
                delete(&tx, key)?;
            }
            for (done, (key, meta, stamp, body)) in receiver.into_iter().enumerate() {
                let reused =
                    known.contains_key(key) && refresh_if_unchanged(&tx, key, stamp, &body)?;
                if !reused {
                    delete(&tx, key)?;
                    tx.execute(
                        "INSERT INTO sessions (key, harness, id, stamp) VALUES (?1, ?2, ?3, ?4)",
                        params![key, harness_name(meta.harness), meta.id, stamp],
                    )?;
                    tx.execute(
                        "INSERT INTO session_text (rowid, body) VALUES (?1, ?2)",
                        params![tx.last_insert_rowid(), body],
                    )?;
                }
                if (done + 1) % 200 == 0 {
                    tx.commit()?;
                    tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                }
                progress(IndexProgress {
                    done: done + 1,
                    total,
                });
            }
            tx.commit()?;
            Ok(())
        })?;

        Ok(SyncStats {
            indexed: total,
            unchanged: current.len() - total,
            removed: removed.len(),
        })
    }

    /// Sessions whose id contains `query` when it is one id-like word, then
    /// Sessions containing every term of `query` (terms shorter than
    /// [`Self::MIN_TERM_CHARS`] are ignored), best matches first.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let mut hits = self.id_hits(query, limit)?;
        for hit in self.text_hits(query, limit)? {
            if hits.len() >= limit {
                break;
            }
            if !hits
                .iter()
                .any(|known| known.harness == hit.harness && known.id == hit.id)
            {
                hits.push(hit);
            }
        }
        Ok(hits)
    }

    /// Sessions whose id contains `query`, ignoring case, so a full id or any
    /// piece of one pasted from a terminal or a log finds its Session.
    fn id_hits(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let fragment = query.trim();
        if !looks_like_session_id(fragment) {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock().expect("search index");
        let mut stmt = conn.prepare(
            "SELECT harness, id FROM sessions
             WHERE instr(lower(id), lower(?1)) > 0
             ORDER BY lower(id) = lower(?1) DESC, id
             LIMIT ?2",
        )?;
        let hits = stmt
            .query_map(params![fragment, limit as i64], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .filter_map(|(harness, id)| {
                let snippet = format!("Session id {id}");
                let start = snippet.to_lowercase().find(&fragment.to_lowercase())?;
                let matched = start..start + fragment.len();
                Some(SearchHit {
                    harness: harness_from_name(&harness)?,
                    matches: vec![matched],
                    snippet,
                    id,
                    found_by: FoundBy::Words,
                })
            })
            .collect();
        Ok(hits)
    }

    fn text_hits(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let words: Vec<&str> = query
            .split_whitespace()
            .filter(|term| term.chars().count() >= Self::MIN_TERM_CHARS)
            .collect();
        let terms: Vec<String> = words
            .iter()
            .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
            .collect();
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock().expect("search index");
        let mut stmt = conn.prepare(
            "SELECT s.harness, s.id, snippet(session_text, 0, ?2, ?3, '…', 64)
             FROM session_text JOIN sessions s ON s.doc = session_text.rowid
             WHERE session_text MATCH ?1
             ORDER BY rank
             LIMIT ?4",
        )?;
        let hits = stmt
            .query_map(
                params![
                    terms.join(" "),
                    MATCH_START.to_string(),
                    MATCH_END.to_string(),
                    limit as i64
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .filter_map(|(harness, id, snippet)| {
                let (snippet, matches) = highlight(&snippet, &words);
                Some(SearchHit {
                    harness: harness_from_name(&harness)?,
                    id,
                    snippet,
                    matches,
                    found_by: FoundBy::Words,
                })
            })
            .collect();
        Ok(hits)
    }

    /// Forgets every indexed Session; the next `sync` indexes all of them again.
    pub fn clear(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch("DELETE FROM session_text; DELETE FROM sessions;")?;
        Ok(())
    }

    pub fn len(&self) -> Result<usize> {
        let conn = self.conn.lock().expect("search index");
        let count: i64 = conn.query_row("SELECT count(*) FROM sessions", [], |row| row.get(0))?;
        Ok(count as usize)
    }

    pub fn is_empty(&self) -> Result<bool> {
        Ok(self.len()? == 0)
    }

    fn stamps(&self) -> Result<HashMap<String, String>> {
        let conn = self.conn.lock().expect("search index");
        let mut stmt = conn.prepare("SELECT key, stamp FROM sessions")?;
        let stamps = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(stamps)
    }
}

/// One word of at least six letters, digits, `-` or `_`, with a digit in
/// it: the shape of every Harness's Session ids, and rarely of prose.
pub fn looks_like_session_id(text: &str) -> bool {
    text.chars().count() >= 6
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && text.chars().any(|c| c.is_ascii_digit())
}

/// Tool output and text past the size limit can change a Session without
/// changing its indexed text. Compare in SQLite to avoid copying it back.
fn refresh_if_unchanged(conn: &Connection, key: &str, stamp: &str, body: &str) -> Result<bool> {
    let updated = conn.execute(
        "UPDATE sessions SET stamp = ?2
         WHERE key = ?1 AND (SELECT body FROM session_text WHERE rowid = sessions.doc) = ?3",
        params![key, stamp, body],
    )?;
    Ok(updated == 1)
}

fn delete(conn: &Connection, key: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM session_text WHERE rowid = (SELECT doc FROM sessions WHERE key = ?1)",
        [key],
    )?;
    conn.execute("DELETE FROM sessions WHERE key = ?1", [key])?;
    Ok(())
}

pub(crate) fn key(harness: Harness, id: &str) -> String {
    format!("{}:{id}", harness_name(harness))
}

pub(crate) fn harness_name(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "claude",
        Harness::Codex => "codex",
        Harness::Droid => "droid",
        Harness::Opencode => "opencode",
        Harness::Antigravity => "antigravity",
    }
}

pub(crate) fn harness_from_name(name: &str) -> Option<Harness> {
    Harness::all()
        .iter()
        .copied()
        .find(|harness| harness_name(*harness) == name)
}

/// Changes whenever the Session's content may have changed.
pub(crate) fn stamp(history: &AgentHistory, meta: &ConversationMeta) -> String {
    if let SessionLocator::OpenCode { id, .. } = meta.locator() {
        return format!(
            "opencode:{}",
            history
                .opencode_reader()
                .session_updated_at(&id)
                .unwrap_or(0)
        );
    }
    if meta.harness == Harness::Antigravity {
        let (len, modified) = crate::antigravity::content_stamp(&meta.file);
        let modified = modified
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        return format!("{}:{len}:{modified}", meta.file.display());
    }
    let path = if meta.kind.is_factory_mission() {
        meta.file.join("progress_log.jsonl")
    } else {
        meta.file.clone()
    };
    let metadata = fs::metadata(&path).ok();
    let modified = metadata
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    format!(
        "{}:{}:{}",
        path.display(),
        metadata.map_or(0, |m| m.len()),
        modified
    )
}

fn session_body(history: &AgentHistory, meta: &ConversationMeta) -> String {
    let Ok(transcript) = history.get_transcript_for(&meta.locator()) else {
        return meta.title().unwrap_or_default().to_string();
    };
    let mut body = String::new();
    if let Some(title) = meta.title() {
        body.push_str(title);
        body.push('\n');
    }
    append_text(&mut body, &transcript);
    let mut seen = HashSet::new();
    for child in transcript
        .tool_calls()
        .filter_map(|call| call.child.as_ref())
    {
        if !seen.insert(child.id.clone()) {
            continue;
        }
        if let Some(child_transcript) = history
            .child_locator(meta, child)
            .and_then(|locator| history.get_transcript_for(&locator).ok())
        {
            append_text(&mut body, &child_transcript);
        }
    }
    body
}

fn append_text(body: &mut String, transcript: &Transcript) {
    for text in transcript.searchable_text() {
        if body.len() >= MAX_BODY_BYTES {
            return;
        }
        if !text.is_empty() {
            body.push_str(prefix(text, MAX_PIECE_BYTES));
            body.push('\n');
        }
    }
}

fn prefix(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Strips the index's match markers and highlights every case-insensitive
/// occurrence of the terms instead: trigram markers can stop a character
/// short of the matched text.
fn highlight(marked: &str, terms: &[&str]) -> (String, Vec<Range<usize>>) {
    let snippet: String = marked
        .chars()
        .filter(|ch| *ch != MATCH_START && *ch != MATCH_END)
        .collect();
    let mut matches: Vec<Range<usize>> = terms
        .iter()
        .flat_map(|term| find_case_insensitive(&snippet, term))
        .collect();
    matches.sort_by_key(|range| range.start);
    matches.dedup_by(|later, earlier| later.start < earlier.end);
    (snippet, matches)
}

fn find_case_insensitive(haystack: &str, needle: &str) -> Vec<Range<usize>> {
    let needle: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    let chars: Vec<(usize, char)> = haystack
        .char_indices()
        .flat_map(|(at, ch)| ch.to_lowercase().map(move |lower| (at, lower)))
        .collect();
    if needle.is_empty() || chars.len() < needle.len() {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut start = 0;
    while start + needle.len() <= chars.len() {
        let window = &chars[start..start + needle.len()];
        if window.iter().map(|(_, ch)| *ch).eq(needle.iter().copied()) {
            let (first, _) = window[0];
            let (last, last_char) = window[needle.len() - 1];
            let end = last
                + haystack[last..]
                    .chars()
                    .next()
                    .map_or(last_char.len_utf8(), char::len_utf8);
            found.push(first..end);
            start += needle.len();
        } else {
            start += 1;
        }
    }
    found
}

/// Reads the stamp of one indexed Session, for tests and diagnostics.
#[cfg(test)]
fn indexed_stamp(index: &SearchIndex, harness: Harness, id: &str) -> Option<String> {
    let conn = index.conn.lock().expect("search index");
    conn.query_row(
        "SELECT stamp FROM sessions WHERE key = ?1",
        [key(harness, id)],
        |row| row.get(0),
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::build_fixture_home;

    fn fixture() -> (tempfile::TempDir, AgentHistory, SearchIndex) {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let roots = build_fixture_home(temp.path(), 1_765_000_000_000).expect("fixtures");
        let index = SearchIndex::open(&temp.path().join("search.sqlite")).expect("index");
        (temp, AgentHistory::with_roots(roots), index)
    }

    #[test]
    fn finds_substrings_case_insensitively_with_highlighted_snippet() {
        let (_temp, history, index) = fixture();
        let sessions = history.list_sessions(None);
        let stats = index.sync(&history, &sessions, |_| {}).expect("sync");
        assert_eq!(stats.indexed, sessions.len());

        let hits = index.search("BACKOFF", 10).expect("search");
        let hit = hits
            .iter()
            .find(|hit| hit.id == "5f0c3a1e-8d2b-4c7a-9e11-0a7d2f6b4c01")
            .expect("retry session found");
        assert!(!hit.matches.is_empty(), "{:?}", hit.snippet);
        let matched = &hit.snippet[hit.matches[0].clone()];
        assert_eq!(matched.to_lowercase(), "backoff");
    }

    #[test]
    fn a_session_id_or_any_piece_of_one_finds_its_session() {
        let (_temp, history, index) = fixture();
        let sessions = history.list_sessions(None);
        index.sync(&history, &sessions, |_| {}).expect("sync");
        let id = "5f0c3a1e-8d2b-4c7a-9e11-0a7d2f6b4c01";

        for query in [id, "5F0C3A1E", "9e11-0a7d2f6b", "  0a7d2f6b4c01 "] {
            let hits = index.search(query, 10).expect("search");
            let first = hits
                .first()
                .unwrap_or_else(|| panic!("nothing for {query:?}"));
            assert_eq!(first.id, id, "{query:?} finds the session first");
            let matched = &first.snippet[first.matches[0].clone()];
            assert_eq!(matched.to_lowercase(), query.trim().to_lowercase());
        }
    }

    #[test]
    fn prose_is_not_mistaken_for_an_id() {
        assert!(!looks_like_session_id("backoff"));
        assert!(!looks_like_session_id("retry billing"));
        assert!(!looks_like_session_id("a1b2"));
        assert!(looks_like_session_id("ses_4f2a9c"));
        assert!(looks_like_session_id("01a2b3c4"));
    }

    #[test]
    fn tool_output_is_not_indexed_but_child_sessions_are() {
        let (_temp, history, index) = fixture();
        let sessions = history.list_sessions(None);
        index.sync(&history, &sessions, |_| {}).expect("sync");

        // Only in a Bash output of the retry session.
        assert!(index
            .search("undeclared crate", 10)
            .expect("search")
            .is_empty());
        // Only in the Codex child thread's answer; found on the parent.
        let hits = index.search("nothing is mocked", 10).expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "01a2b3c4-0000-7000-8000-00000000c001");
    }

    #[test]
    fn second_sync_skips_unchanged_and_drops_removed_sessions() {
        let (_temp, history, index) = fixture();
        let mut sessions = history.list_sessions(None);
        index.sync(&history, &sessions, |_| {}).expect("sync");
        let removed = sessions.pop().expect("a session");

        let stats = index.sync(&history, &sessions, |_| {}).expect("resync");
        assert_eq!(stats.indexed, 0);
        assert_eq!(stats.removed, 1);
        assert!(indexed_stamp(&index, removed.harness, &removed.id).is_none());
        assert_eq!(index.len().expect("len"), sessions.len());
    }

    #[test]
    fn a_change_that_adds_no_text_keeps_the_indexed_row() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let roots = crate::unified::HistoryRoots::under_home(temp.path());
        let project = roots.claude_projects.join("-work");
        fs::create_dir_all(&project).expect("project");
        let file = project.join("s.jsonl");
        let index = SearchIndex::open(&temp.path().join("search.sqlite")).expect("index");
        let history = AgentHistory::with_roots(roots);
        let mut lines = String::new();
        let mut append_and_sync = |line: &str| {
            lines.push_str(line);
            lines.push('\n');
            fs::write(&file, &lines).expect("write");
            let stats = index
                .sync(&history, &history.list_sessions(None), |_| {})
                .expect("sync");
            assert_eq!(stats.indexed, 1);
            let conn = index.conn.lock().expect("search index");
            conn.query_row("SELECT total_changes(), stamp FROM sessions", [], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .expect("row")
        };
        append_and_sync(
            r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"start here"}}"#,
        );
        let call = append_and_sync(
            r#"{"type":"assistant","uuid":"a1","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo test"}}]}}"#,
        );
        let output = append_and_sync(
            r#"{"type":"user","uuid":"r1","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"all green"}]}}"#,
        );
        assert_eq!(output.0 - call.0, 1, "only the stamp is written");
        assert_ne!(output.1, call.1, "the new stamp is recorded");

        append_and_sync(
            r#"{"type":"user","uuid":"u2","message":{"role":"user","content":"now deploy it"}}"#,
        );

        assert_eq!(index.len().expect("len"), 1);
        assert_eq!(index.search("deploy", 5).expect("search").len(), 1);
        assert_eq!(index.search("start here", 5).expect("search").len(), 1);
    }

    #[test]
    fn highlight_covers_whole_terms_in_any_case() {
        let (snippet, matches) = highlight("Add \u{E000}Backof\u{E001}f — backoff", &["backoff"]);
        let found: Vec<&str> = matches
            .iter()
            .map(|range| &snippet[range.clone()])
            .collect();
        assert_eq!(found, ["Backoff", "backoff"]);
        let (snippet, matches) = highlight("Ärger über ÜBER", &["über"]);
        let found: Vec<&str> = matches
            .iter()
            .map(|range| &snippet[range.clone()])
            .collect();
        assert_eq!(found, ["über", "ÜBER"]);
    }

    #[test]
    fn short_terms_are_ignored_and_quotes_are_literal() {
        let (_temp, history, index) = fixture();
        index
            .sync(&history, &history.list_sessions(None), |_| {})
            .expect("sync");
        assert!(index.search("ab", 10).expect("short").is_empty());
        assert!(index.search("\"unbalanced", 10).is_ok());
        assert!(!index.search("to dark mode", 10).expect("and").is_empty());
    }
}
