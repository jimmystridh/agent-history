//! The semantic index: one vector per Passage, in `semantic.sqlite` next to
//! the keyword index. Vectors are stored as int8 with a per-vector scale and
//! searched by brute force in memory, which takes milliseconds at the size of
//! a personal history.

use fs2::FileExt;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use super::embedder::Embedder;
use super::passages::passages;
use crate::error::{HistoryError, Result};
use crate::harness::Harness;
use crate::reader::ConversationMeta;
use crate::search::{harness_from_name, harness_name, key, stamp, IndexProgress, SyncStats};
use crate::unified::AgentHistory;

const SCHEMA_VERSION: i64 = 1;
/// Longest excerpt of the best Passage shown with a hit.
const SNIPPET_CHARS: usize = 240;
/// Written work is committed at least this often, so an interrupted first
/// build keeps what it finished.
const COMMIT_EVERY: Duration = Duration::from_secs(2);

pub struct SemanticIndex {
    path: PathBuf,
    conn: Mutex<Connection>,
    /// The loaded vectors, and SQLite's `data_version` when they were read:
    /// it changes when another connection (another frontend) commits.
    vectors: Mutex<Option<(i64, Arc<Vectors>)>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SemanticHit {
    pub harness: Harness,
    pub id: String,
    /// The start of the Passage that matched best.
    pub passage: String,
    /// Cosine similarity of that Passage, from -1 to 1.
    pub score: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SemanticStats {
    pub sessions: usize,
    pub passages: usize,
}

/// Every stored vector, flattened for scanning.
struct Vectors {
    dimensions: usize,
    rows: Vec<VectorRow>,
    values: Vec<i8>,
}

struct VectorRow {
    doc: i64,
    ord: i64,
    scale: f32,
}

/// A vector as the index stores it: int8 values and their scale.
#[derive(Debug, Clone, PartialEq)]
struct StoredVector {
    scale: f64,
    values: Vec<u8>,
}

/// A Session's Passages with their vectors, waiting to be written.
struct Embedded {
    /// Position in the list of stale Sessions.
    at: usize,
    passages: Vec<(String, StoredVector)>,
}

impl SemanticIndex {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(30))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version != SCHEMA_VERSION {
            conn.execute_batch(
                "DROP TABLE IF EXISTS info;
                 DROP TABLE IF EXISTS sessions;
                 DROP TABLE IF EXISTS passages;",
            )?;
        }
        conn.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS info (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS sessions (
                 doc INTEGER PRIMARY KEY, key TEXT NOT NULL UNIQUE,
                 harness TEXT NOT NULL, id TEXT NOT NULL, stamp TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS passages (
                 doc INTEGER NOT NULL, ord INTEGER NOT NULL, text TEXT NOT NULL,
                 scale REAL NOT NULL, vector BLOB NOT NULL, PRIMARY KEY (doc, ord));
             PRAGMA user_version = {SCHEMA_VERSION};"
        ))?;
        Ok(Self {
            path: path.to_path_buf(),
            conn: Mutex::new(conn),
            vectors: Mutex::new(None),
        })
    }

    /// The index file in agent-history's data directory.
    pub fn path_for(data_dir: &Path) -> PathBuf {
        data_dir.join("semantic.sqlite")
    }

    /// Embeds new and changed Sessions and drops ones that no longer exist,
    /// newest first. A changed Session keeps the vectors of the Passages it
    /// already had, so an append costs only the new ones. Returns `None`
    /// without doing anything when another frontend is already syncing. Stops
    /// between Sessions once `cancel` is set, keeping what it finished.
    pub fn sync(
        &self,
        history: &AgentHistory,
        sessions: &[ConversationMeta],
        embedder: &mut dyn Embedder,
        mut progress: impl FnMut(IndexProgress),
        cancel: &AtomicBool,
    ) -> Result<Option<SyncStats>> {
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.path.with_extension("sqlite.sync-lock"))?;
        if lock.try_lock_exclusive().is_err() {
            return Ok(None);
        }

        self.use_model(embedder.model_id())?;
        let known = self.stamps()?;
        let mut current: Vec<(String, &ConversationMeta, String)> = sessions
            .iter()
            .map(|meta| (key(meta.harness, &meta.id), meta, stamp(history, meta)))
            .collect();
        current.sort_by_key(|(_, meta, _)| std::cmp::Reverse(meta.updated_at.or(meta.created_at)));
        let removed: Vec<&String> = {
            let current_keys: HashSet<&String> = current.iter().map(|(key, ..)| key).collect();
            known
                .keys()
                .filter(|key| !current_keys.contains(key))
                .collect()
        };
        let stale: Vec<&(String, &ConversationMeta, String)> = current
            .iter()
            .filter(|(key, _, stamp)| known.get(key) != Some(stamp))
            .collect();

        {
            let mut conn = self.conn.lock().expect("semantic index");
            let tx = conn.transaction()?;
            for key in &removed {
                delete(&tx, key)?;
            }
            tx.commit()?;
        }
        if !removed.is_empty() {
            self.forget_vectors();
        }

        let total = stale.len();
        progress(IndexProgress { done: 0, total });
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get().min(4));
        let next = AtomicUsize::new(0);
        let (sender, receiver) = mpsc::sync_channel::<(usize, Vec<String>)>(workers * 2);
        let result = std::thread::scope(|scope| -> Result<usize> {
            for _ in 0..workers {
                let sender = sender.clone();
                let (stale, next) = (&stale, &next);
                scope.spawn(move || loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some((_, meta, _)) = stale.get(at) else {
                        break;
                    };
                    let texts = history
                        .get_transcript_for(&meta.locator())
                        .map(|transcript| passages(meta.title(), &transcript))
                        .unwrap_or_default();
                    if sender.send((at, texts)).is_err() {
                        break;
                    }
                });
            }
            drop(sender);
            // Owned here, so it closes when this closure returns, however it
            // returns: a worker blocked on a full channel then gives up
            // instead of keeping the scope from joining.
            let receiver = receiver;

            let mut pending: Vec<Embedded> = Vec::new();
            let mut last_commit = Instant::now();
            let mut done = 0;
            for (at, texts) in receiver.iter() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let (key, ..) = stale[at];
                let passages = self.embed_new_passages(key, texts, embedder)?;
                pending.push(Embedded { at, passages });
                done += 1;
                if last_commit.elapsed() >= COMMIT_EVERY {
                    self.write(&stale, pending.drain(..))?;
                    last_commit = Instant::now();
                }
                progress(IndexProgress { done, total });
            }
            self.write(&stale, pending.drain(..))?;
            Ok(done)
        });
        let done = result?;
        if cancel.load(Ordering::Relaxed) {
            return Err(HistoryError::Cancelled);
        }
        Ok(Some(SyncStats {
            indexed: done,
            unchanged: current.len() - total,
            removed: removed.len(),
        }))
    }

    /// Sessions whose Passages are closest in meaning to `query`, best first,
    /// one hit per Session.
    pub fn search(
        &self,
        embedder: &mut dyn Embedder,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SemanticHit>> {
        self.search_where(embedder, query, limit, &|_, _| true)
    }

    /// [`Self::search`] among the Sessions `keep` accepts.
    pub fn search_where(
        &self,
        embedder: &mut dyn Embedder,
        query: &str,
        limit: usize,
        keep: &dyn Fn(Harness, &str) -> bool,
    ) -> Result<Vec<SemanticHit>> {
        if query.trim().is_empty() || self.model()?.as_deref() != Some(embedder.model_id()) {
            return Ok(Vec::new());
        }
        let floor = embedder.relevance_floor();
        let query = embedder.embed_query(query)?;
        let mut hits = self.nearest(&query, None, limit, keep)?;
        hits.retain(|hit| hit.score >= floor);
        Ok(hits)
    }

    /// Sessions closest in meaning to the given one, best first.
    pub fn similar(&self, harness: Harness, id: &str, limit: usize) -> Result<Vec<SemanticHit>> {
        let Some(doc) = self.doc(harness, id)? else {
            return Ok(Vec::new());
        };
        let vectors = self.vectors()?;
        let mut centroid = vec![0.0; vectors.dimensions];
        for (at, row) in vectors.rows.iter().enumerate() {
            if row.doc == doc {
                for (sum, value) in centroid.iter_mut().zip(vectors.row(at)) {
                    *sum += *value as f32 * row.scale;
                }
            }
        }
        if centroid.iter().all(|value| *value == 0.0) {
            return Ok(Vec::new());
        }
        let centroid = super::embedder::normalize(centroid);
        self.nearest(&centroid, Some(doc), limit, &|_, _| true)
    }

    /// Whether the Session has been embedded in its current state.
    pub fn contains(&self, harness: Harness, id: &str) -> Result<bool> {
        Ok(self.doc(harness, id)?.is_some())
    }

    pub fn stats(&self) -> Result<SemanticStats> {
        let conn = self.conn.lock().expect("semantic index");
        let sessions: i64 =
            conn.query_row("SELECT count(*) FROM sessions", [], |row| row.get(0))?;
        let passages: i64 =
            conn.query_row("SELECT count(*) FROM passages", [], |row| row.get(0))?;
        Ok(SemanticStats {
            sessions: sessions as usize,
            passages: passages as usize,
        })
    }

    /// Forgets every vector; the next `sync` embeds everything again.
    pub fn clear(&self) -> Result<()> {
        let conn = self.conn.lock().expect("semantic index");
        conn.execute_batch("DELETE FROM passages; DELETE FROM sessions;")?;
        drop(conn);
        self.forget_vectors();
        Ok(())
    }

    fn nearest(
        &self,
        query: &[f32],
        skip: Option<i64>,
        limit: usize,
        keep: &dyn Fn(Harness, &str) -> bool,
    ) -> Result<Vec<SemanticHit>> {
        let vectors = self.vectors()?;
        if vectors.dimensions != query.len() {
            return Ok(Vec::new());
        }
        let kept = self.kept_docs(keep)?;
        let mut best: HashMap<i64, (f32, i64)> = HashMap::new();
        for (at, row) in vectors.rows.iter().enumerate() {
            if Some(row.doc) == skip || !kept.contains(&row.doc) {
                continue;
            }
            let dot: f32 = vectors
                .row(at)
                .iter()
                .zip(query)
                .map(|(value, weight)| *value as f32 * weight)
                .sum();
            let score = dot * row.scale;
            let entry = best.entry(row.doc).or_insert((f32::MIN, row.ord));
            if score > entry.0 {
                *entry = (score, row.ord);
            }
        }
        let mut ranked: Vec<(i64, f32, i64)> = best
            .into_iter()
            .map(|(doc, (score, ord))| (doc, score, ord))
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        ranked.truncate(limit);

        let conn = self.conn.lock().expect("semantic index");
        let mut hits = Vec::with_capacity(ranked.len());
        for (doc, score, ord) in ranked {
            let found = conn
                .query_row(
                    "SELECT s.harness, s.id, p.text FROM sessions s
                     JOIN passages p ON p.doc = s.doc AND p.ord = ?2
                     WHERE s.doc = ?1",
                    params![doc, ord],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    },
                )
                .optional()?;
            if let Some((harness, id, text)) = found {
                if let Some(harness) = harness_from_name(&harness) {
                    hits.push(SemanticHit {
                        harness,
                        id,
                        passage: excerpt(&text),
                        score,
                    });
                }
            }
        }
        Ok(hits)
    }

    /// Pairs each of a Session's Passages with its vector, running the model
    /// only on text the index doesn't already hold for that Session.
    fn embed_new_passages(
        &self,
        key: &str,
        texts: Vec<String>,
        embedder: &mut dyn Embedder,
    ) -> Result<Vec<(String, StoredVector)>> {
        let mut vectors = self.stored_vectors(key)?;
        let mut queued = HashSet::new();
        let new: Vec<String> = texts
            .iter()
            .filter(|text| !vectors.contains_key(*text) && queued.insert(text.as_str()))
            .cloned()
            .collect();
        if !new.is_empty() {
            let embedded = embedder.embed_passages(&new)?;
            vectors.extend(new.into_iter().zip(embedded.iter().map(|v| quantize(v))));
        }
        Ok(texts
            .into_iter()
            .filter_map(|text| {
                let vector = vectors.get(&text)?.clone();
                Some((text, vector))
            })
            .collect())
    }

    /// The vectors stored for one Session, by Passage text.
    fn stored_vectors(&self, key: &str) -> Result<HashMap<String, StoredVector>> {
        let conn = self.conn.lock().expect("semantic index");
        let mut stmt = conn.prepare_cached(
            "SELECT p.text, p.scale, p.vector FROM passages p
             JOIN sessions s ON s.doc = p.doc
             WHERE s.key = ?1",
        )?;
        let vectors = stmt
            .query_map([key], |row| {
                Ok((
                    row.get(0)?,
                    StoredVector {
                        scale: row.get(1)?,
                        values: row.get(2)?,
                    },
                ))
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(vectors)
    }

    fn write(
        &self,
        stale: &[&(String, &ConversationMeta, String)],
        done: impl Iterator<Item = Embedded>,
    ) -> Result<()> {
        let mut conn = self.conn.lock().expect("semantic index");
        let tx = conn.transaction()?;
        let mut wrote = false;
        for Embedded { at, passages } in done {
            let (key, meta, stamp) = stale[at];
            delete(&tx, key)?;
            tx.execute(
                "INSERT INTO sessions (key, harness, id, stamp) VALUES (?1, ?2, ?3, ?4)",
                params![key, harness_name(meta.harness), meta.id, stamp],
            )?;
            let doc = tx.last_insert_rowid();
            for (ord, (text, vector)) in passages.iter().enumerate() {
                tx.execute(
                    "INSERT INTO passages (doc, ord, text, scale, vector) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![doc, ord as i64, text, vector.scale, vector.values],
                )?;
            }
            wrote = true;
        }
        tx.commit()?;
        drop(conn);
        if wrote {
            self.forget_vectors();
        }
        Ok(())
    }

    /// Records the model in use, dropping every vector made by another one.
    fn use_model(&self, model: &str) -> Result<()> {
        if self.model()?.as_deref() == Some(model) {
            return Ok(());
        }
        self.clear()?;
        let conn = self.conn.lock().expect("semantic index");
        conn.execute(
            "INSERT OR REPLACE INTO info (key, value) VALUES ('model', ?1)",
            [model],
        )?;
        Ok(())
    }

    fn model(&self) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("semantic index");
        Ok(conn
            .query_row("SELECT value FROM info WHERE key = 'model'", [], |row| {
                row.get(0)
            })
            .optional()?)
    }

    fn kept_docs(&self, keep: &dyn Fn(Harness, &str) -> bool) -> Result<HashSet<i64>> {
        let conn = self.conn.lock().expect("semantic index");
        let mut stmt = conn.prepare("SELECT doc, harness, id FROM sessions")?;
        let docs = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .filter_map(|row| row.ok())
            .filter(|(_, harness, id)| harness_from_name(harness).is_some_and(|h| keep(h, id)))
            .map(|(doc, ..)| doc)
            .collect();
        Ok(docs)
    }

    fn doc(&self, harness: Harness, id: &str) -> Result<Option<i64>> {
        let conn = self.conn.lock().expect("semantic index");
        Ok(conn
            .query_row(
                "SELECT doc FROM sessions WHERE key = ?1",
                [key(harness, id)],
                |row| row.get(0),
            )
            .optional()?)
    }

    fn stamps(&self) -> Result<HashMap<String, String>> {
        let conn = self.conn.lock().expect("semantic index");
        let mut stmt = conn.prepare("SELECT key, stamp FROM sessions")?;
        let stamps = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(stamps)
    }

    fn forget_vectors(&self) {
        *self.vectors.lock().expect("semantic vectors") = None;
    }

    fn vectors(&self) -> Result<Arc<Vectors>> {
        let mut cached = self.vectors.lock().expect("semantic vectors");
        let conn = self.conn.lock().expect("semantic index");
        let version: i64 = conn.query_row("PRAGMA data_version", [], |row| row.get(0))?;
        if let Some((read_at, vectors)) = cached.as_ref() {
            if *read_at == version {
                return Ok(vectors.clone());
            }
        }
        let mut stmt = conn.prepare("SELECT doc, ord, scale, vector FROM passages")?;
        let mut vectors = Vectors {
            dimensions: 0,
            rows: Vec::new(),
            values: Vec::new(),
        };
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let bytes: Vec<u8> = row.get(3)?;
            if vectors.dimensions == 0 {
                vectors.dimensions = bytes.len();
            }
            if bytes.len() != vectors.dimensions {
                continue;
            }
            vectors.rows.push(VectorRow {
                doc: row.get(0)?,
                ord: row.get(1)?,
                scale: row.get::<_, f64>(2)? as f32,
            });
            vectors
                .values
                .extend(bytes.into_iter().map(|byte| byte as i8));
        }
        let vectors = Arc::new(vectors);
        *cached = Some((version, vectors.clone()));
        Ok(vectors)
    }
}

impl Vectors {
    fn row(&self, at: usize) -> &[i8] {
        &self.values[at * self.dimensions..(at + 1) * self.dimensions]
    }
}

fn delete(conn: &Connection, key: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM passages WHERE doc = (SELECT doc FROM sessions WHERE key = ?1)",
        [key],
    )?;
    conn.execute("DELETE FROM sessions WHERE key = ?1", [key])?;
    Ok(())
}

/// int8 values and the scale that turns them back into the vector:
/// `vector[i] ≈ values[i] * scale`.
fn quantize(vector: &[f32]) -> StoredVector {
    let largest = vector
        .iter()
        .fold(0.0_f32, |max, value| max.max(value.abs()));
    if largest == 0.0 {
        return StoredVector {
            scale: 0.0,
            values: vec![0; vector.len()],
        };
    }
    let scale = largest / 127.0;
    let values = vector
        .iter()
        .map(|value| (value / scale).round().clamp(-127.0, 127.0) as i8 as u8)
        .collect();
    StoredVector {
        scale: scale as f64,
        values,
    }
}

fn excerpt(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= SNIPPET_CHARS {
        return flat;
    }
    let mut cut: String = flat.chars().take(SNIPPET_CHARS).collect();
    if let Some(space) = cut.rfind(' ') {
        cut.truncate(space);
    }
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::build_fixture_home;
    use crate::semantic::WordHashEmbedder;

    fn fixture() -> (tempfile::TempDir, AgentHistory, SemanticIndex) {
        let home = tempfile::tempdir().unwrap();
        let history =
            AgentHistory::with_roots(build_fixture_home(home.path(), 1_765_000_000_000).unwrap());
        let index = SemanticIndex::open(&home.path().join("semantic.sqlite")).unwrap();
        (home, history, index)
    }

    fn sync(history: &AgentHistory, index: &SemanticIndex) -> SyncStats {
        let sessions = history.list_sessions(None);
        index
            .sync(
                history,
                &sessions,
                &mut WordHashEmbedder,
                |_| {},
                &AtomicBool::new(false),
            )
            .unwrap()
            .expect("no other sync running")
    }

    #[test]
    fn quantized_vectors_keep_their_direction() {
        let vector = super::super::embedder::normalize(vec![0.3, -0.7, 0.05, 0.6]);
        let stored = quantize(&vector);
        let restored: Vec<f32> = stored
            .values
            .iter()
            .map(|value| *value as i8 as f32 * stored.scale as f32)
            .collect();
        let cosine: f32 = vector.iter().zip(&restored).map(|(a, b)| a * b).sum();
        assert!(cosine > 0.999, "cosine {cosine}");
    }

    #[test]
    fn finds_the_session_whose_passages_share_the_query_words() {
        let (_home, history, index) = fixture();
        let stats = sync(&history, &index);
        assert!(stats.indexed > 0);

        let first = &history.list_sessions(None)[0];
        let prompt = history
            .get_transcript_for(&first.locator())
            .unwrap()
            .first_user_text()
            .unwrap()
            .to_string();
        let hits = index.search(&mut WordHashEmbedder, &prompt, 3).unwrap();

        assert_eq!(hits[0].id, first.id, "{hits:?}");
        assert!(hits[0].score > 0.5, "score {}", hits[0].score);
        assert!(!hits[0].passage.is_empty());
    }

    #[test]
    fn second_sync_embeds_nothing_and_a_new_model_starts_over() {
        let (_home, history, index) = fixture();
        let first = sync(&history, &index);
        let second = sync(&history, &index);
        assert_eq!(second.indexed, 0);
        assert_eq!(second.unchanged, first.indexed + first.unchanged);

        index.use_model("another-model").unwrap();
        assert_eq!(index.stats().unwrap().sessions, 0);
        assert!(index
            .search(&mut WordHashEmbedder, "anything", 5)
            .unwrap()
            .is_empty());
    }

    /// Records which Passages the model was asked to embed.
    #[derive(Default)]
    struct RecordingEmbedder {
        embedded: Vec<String>,
    }

    impl Embedder for RecordingEmbedder {
        fn model_id(&self) -> &str {
            WordHashEmbedder.model_id()
        }
        fn relevance_floor(&self) -> f32 {
            WordHashEmbedder.relevance_floor()
        }
        fn embed_passages(&mut self, passages: &[String]) -> Result<Vec<Vec<f32>>> {
            self.embedded.extend_from_slice(passages);
            WordHashEmbedder.embed_passages(passages)
        }
        fn embed_query(&mut self, query: &str) -> Result<Vec<f32>> {
            WordHashEmbedder.embed_query(query)
        }
    }

    fn exchange(number: usize) -> String {
        format!(
            "{{\"type\":\"user\",\"uuid\":\"u{number}\",\"message\":{{\"role\":\"user\",\"content\":\"question {number}\"}}}}\n\
             {{\"type\":\"assistant\",\"uuid\":\"a{number}\",\"message\":{{\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"answer {number}\"}}]}}}}\n"
        )
    }

    fn stored_passages(index: &SemanticIndex, key: &str) -> Vec<(i64, String, StoredVector)> {
        let conn = index.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT ord, text, scale, vector FROM passages
                 WHERE doc = (SELECT doc FROM sessions WHERE key = ?1) ORDER BY ord",
            )
            .unwrap();
        let rows = stmt
            .query_map([key], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    StoredVector {
                        scale: row.get(2)?,
                        values: row.get(3)?,
                    },
                ))
            })
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        rows
    }

    #[test]
    fn an_append_embeds_only_the_new_passages() {
        let home = tempfile::tempdir().unwrap();
        let roots = crate::unified::HistoryRoots::under_home(home.path());
        let project = roots.claude_projects.join("-work");
        fs::create_dir_all(&project).unwrap();
        let file = project.join("11111111-2222-4333-8444-555555555555.jsonl");
        fs::write(&file, (0..5).map(exchange).collect::<String>()).unwrap();
        let history = AgentHistory::with_roots(roots);
        let index = SemanticIndex::open(&home.path().join("semantic.sqlite")).unwrap();
        let sync_recorded = |index: &SemanticIndex| {
            let mut embedder = RecordingEmbedder::default();
            index
                .sync(
                    &history,
                    &history.list_sessions(None),
                    &mut embedder,
                    |_| {},
                    &AtomicBool::new(false),
                )
                .unwrap()
                .expect("no other sync running");
            embedder.embedded
        };
        assert_eq!(sync_recorded(&index).len(), 5);

        let appended = fs::read_to_string(&file).unwrap() + &exchange(5);
        fs::write(&file, &appended).unwrap();

        assert_eq!(sync_recorded(&index), ["question 5\n\nanswer 5"]);
        let session = &history.list_sessions(None)[0];
        let session_key = key(session.harness, &session.id);
        let rebuilt = SemanticIndex::open(&home.path().join("rebuilt.sqlite")).unwrap();
        assert_eq!(sync_recorded(&rebuilt).len(), 6);
        assert_eq!(
            stored_passages(&index, &session_key),
            stored_passages(&rebuilt, &session_key),
            "the same index as embedding everything again"
        );
    }

    #[test]
    fn similar_sessions_exclude_the_session_itself() {
        let (_home, history, index) = fixture();
        sync(&history, &index);
        let session = &history.list_sessions(None)[0];

        let similar = index.similar(session.harness, &session.id, 50).unwrap();

        assert!(!similar.is_empty());
        assert!(similar.iter().all(|hit| hit.id != session.id));
    }

    #[test]
    fn a_cancelled_sync_keeps_what_it_finished_and_stops() {
        let (_home, history, index) = fixture();
        let sessions = history.list_sessions(None);
        let cancel = AtomicBool::new(false);
        let result = index.sync(
            &history,
            &sessions,
            &mut WordHashEmbedder,
            |progress| {
                if progress.done == 1 {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
            &cancel,
        );

        assert!(matches!(result, Err(HistoryError::Cancelled)));
        let kept = index.stats().unwrap().sessions;
        assert!(kept >= 1 && kept < sessions.len(), "kept {kept}");
    }

    #[test]
    fn cancelling_while_workers_wait_to_hand_over_transcripts_returns() {
        struct SlowEmbedder(WordHashEmbedder);
        impl Embedder for SlowEmbedder {
            fn model_id(&self) -> &str {
                self.0.model_id()
            }
            fn relevance_floor(&self) -> f32 {
                self.0.relevance_floor()
            }
            fn embed_passages(&mut self, passages: &[String]) -> Result<Vec<Vec<f32>>> {
                std::thread::sleep(std::time::Duration::from_millis(200));
                self.0.embed_passages(passages)
            }
            fn embed_query(&mut self, query: &str) -> Result<Vec<f32>> {
                self.0.embed_query(query)
            }
        }

        let (home, history, index) = fixture();
        let (finished, outcome) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _home = home;
            // Far more Sessions than the hand-over channel holds, so the
            // parsing workers fill it while the slow embedder works.
            let sessions: Vec<ConversationMeta> =
                std::iter::repeat_n(history.list_sessions(None), 20)
                    .flatten()
                    .collect();
            let cancel = AtomicBool::new(false);
            let result = index.sync(
                &history,
                &sessions,
                &mut SlowEmbedder(WordHashEmbedder),
                |progress| {
                    if progress.done == 1 {
                        cancel.store(true, Ordering::Relaxed);
                    }
                },
                &cancel,
            );
            let _ = finished.send(matches!(result, Err(HistoryError::Cancelled)));
        });

        let cancelled = outcome
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("sync returns once cancelled");
        assert!(cancelled);
    }

    #[test]
    fn a_search_sees_vectors_another_connection_wrote() {
        let (home, history, reader) = fixture();
        let session = &history.list_sessions(None)[0];
        assert!(reader
            .similar(session.harness, &session.id, 5)
            .unwrap()
            .is_empty());

        let writer = SemanticIndex::open(&home.path().join("semantic.sqlite")).unwrap();
        sync(&history, &writer);

        assert!(!reader
            .similar(session.harness, &session.id, 5)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_second_frontend_skips_syncing_while_one_is_running() {
        let (home, history, index) = fixture();
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(home.path().join("semantic.sqlite.sync-lock"))
            .unwrap();
        lock.lock_exclusive().unwrap();

        let result = index
            .sync(
                &history,
                &history.list_sessions(None),
                &mut WordHashEmbedder,
                |_| {},
                &AtomicBool::new(false),
            )
            .unwrap();

        assert!(result.is_none());
    }
}
