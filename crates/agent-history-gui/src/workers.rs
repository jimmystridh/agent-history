//! Work that runs off the UI thread. Each worker sends its results to the
//! app's inbox and wakes the window; `App::drain` applies them in `poll`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use agent_history_lib::semantic::{
    self, Meaning, SearchMode, SemanticEvent, SemanticRequest, SemanticWorker,
};
use agent_history_lib::{
    AgentHistory, AntigravityReader, Blocker, ConversationMeta, HistoryRoots, IndexProgress,
    SearchHit, SearchIndex, SemanticSearch, SemanticStatus, SessionLocator, SessionScope,
    SyncStats, TailChange, Transcript,
};
use rune::Waker;

use crate::catalog::{self, Entry, SessionKey};

/// The session list is re-read when the history changes on disk, at most
/// this often while it keeps changing (an agent writing every second).
const CATALOG_MIN_INTERVAL: Duration = Duration::from_secs(3);
/// Between reloads the worker rests at least this many times as long as the
/// last reload took, so a slow history never keeps a core busy.
const CATALOG_REST_FACTOR: u32 = 5;
/// And at least this often, in case a change was not reported.
const CATALOG_FALLBACK: Duration = Duration::from_secs(60);
/// How often the open Transcript checks for new lines. Bursts of appends
/// within one interval arrive as one update, so a busy agent re-lays the
/// transcript at most this often.
const TAIL_INTERVAL: Duration = Duration::from_millis(250);
/// How often the search index catches up with the history.
const INDEX_INTERVAL: Duration = Duration::from_secs(60);
/// How often the semantic index embeds new and changed Sessions.
const SEMANTIC_INTERVAL: Duration = Duration::from_secs(120);
/// Search hits asked of each index.
const SEARCH_HITS: usize = 50;

pub enum Message {
    Picture(u64, std::path::PathBuf, Option<crate::visual::Bitmap>),
    Activity(std::collections::HashMap<SessionKey, agent_history_lib::Activity>),
    Catalog {
        scope: SessionScope,
        entries: Vec<Entry>,
        stars: std::collections::HashSet<crate::catalog::SessionKey>,
        labels: agent_history_lib::LabelBook,
    },
    Transcript {
        generation: u64,
        transcript: Arc<Transcript>,
        change: TailChange,
    },
    TranscriptFailed {
        generation: u64,
        error: String,
    },
    Child {
        generation: u64,
        call: String,
        transcript: Result<Arc<Transcript>, String>,
    },
    IndexProgress(IndexProgress),
    IndexReady(Result<SyncStats, String>),
    SearchResults {
        query: String,
        hits: Vec<SearchHit>,
    },
    /// Sessions closest in meaning to `key`.
    SimilarResults {
        key: SessionKey,
        hits: Vec<SearchHit>,
    },
    Semantic(SemanticEvent),
    ToolOutputScan {
        query: String,
        scanned: usize,
        total: usize,
    },
    ActionDone(ActionOutcome),
    Blocker {
        key: SessionKey,
        blocker: Option<Blocker>,
    },
}

pub struct SearchRequest {
    pub query: String,
    pub scope: Option<std::collections::HashSet<SessionKey>>,
    /// Asks for the Sessions closest in meaning to this one instead.
    pub similar_to: Option<SessionKey>,
    /// Sessions to read for matches in Tool call output, most relevant
    /// first; `None` searches the index only.
    pub tool_output: Option<Arc<Vec<ConversationMeta>>>,
}

const SCAN_REPORT_INTERVAL: Duration = Duration::from_millis(200);

/// Streams hits from Tool call output until every Session is read or a
/// newer request arrives, which it hands back.
fn scan_tool_output(
    history: &AgentHistory,
    query: &str,
    sessions: &[ConversationMeta],
    requests: &Receiver<SearchRequest>,
    outbox: &Outbox,
) -> Option<SearchRequest> {
    let mut found = Vec::new();
    let mut reported = Instant::now();
    for (index, meta) in sessions.iter().enumerate() {
        if let Ok(newer) = requests.try_recv() {
            return Some(newer);
        }
        if let Ok(transcript) = history.get_transcript_for(&meta.locator()) {
            found.extend(agent_history_lib::tool_output::hit(
                meta,
                &transcript,
                query,
            ));
        }
        let scanned = index + 1;
        if reported.elapsed() >= SCAN_REPORT_INTERVAL || scanned == sessions.len() {
            reported = Instant::now();
            let hits = std::mem::take(&mut found);
            let (query, total) = (query.to_string(), sessions.len());
            if !hits.is_empty()
                && !outbox.send(Message::SearchResults {
                    query: query.clone(),
                    hits,
                })
            {
                return None;
            }
            if !outbox.send(Message::ToolOutputScan {
                query,
                scanned,
                total,
            }) {
                return None;
            }
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct ActionOutcome {
    pub message: String,
    pub detail: Option<String>,
    pub failed: bool,
    /// Session to select once the list has the result.
    pub select: Option<crate::catalog::SessionKey>,
    /// Whether the session list should be re-read now.
    pub refresh: bool,
    /// What the toast's Undo button reverses, if it has one.
    pub undo: Option<crate::state::Undo>,
}

#[derive(Clone)]
pub struct Outbox {
    tx: Sender<Message>,
    waker: Arc<OnceLock<Waker>>,
}

impl Outbox {
    pub fn send(&self, message: Message) -> bool {
        let sent = self.tx.send(message).is_ok();
        if let Some(wake) = self.waker.get() {
            wake();
        }
        sent
    }
}

enum CatalogEvent {
    Scope(SessionScope),
    Changed,
}

pub struct Workers {
    pub history: Arc<AgentHistory>,
    outbox: Outbox,
    pub inbox: Receiver<Message>,
    waker: Arc<OnceLock<Waker>>,
    catalog: Arc<Sender<CatalogEvent>>,
    _watcher: Option<notify::RecommendedWatcher>,
    tail_generation: [Arc<AtomicU64>; 2],
    search: Option<Sender<SearchRequest>>,
    blockers: Option<Sender<(SessionKey, ConversationMeta)>>,
    rebuild: Option<Sender<()>>,
    index: Arc<Mutex<Option<Arc<SearchIndex>>>>,
    semantic: Option<Arc<SemanticWorker>>,
    /// Whether an open Session keeps following appends after its first read.
    pub follow: bool,
}

impl Workers {
    pub fn start(
        history: Arc<AgentHistory>,
        roots: &HistoryRoots,
        scope: SessionScope,
        background: bool,
        semantic: SemanticSearch,
    ) -> Self {
        let (tx, inbox) = mpsc::channel();
        let waker = Arc::new(OnceLock::new());
        let outbox = Outbox {
            tx,
            waker: waker.clone(),
        };
        let (catalog, catalog_requests) = mpsc::channel();
        let mut workers = Self {
            history,
            outbox,
            inbox,
            waker,
            catalog: Arc::new(catalog.clone()),
            _watcher: if background {
                watch(roots, catalog)
            } else {
                None
            },
            tail_generation: std::array::from_fn(|i| Arc::new(AtomicU64::new(i as u64))),
            search: None,
            blockers: None,
            rebuild: None,
            index: Arc::new(Mutex::new(None)),
            semantic: None,
            follow: true,
        };
        if background {
            let first_listing = workers.spawn_catalog(scope, catalog_requests);
            workers.spawn_index(scope, first_listing);
            if semantic.status() != SemanticStatus::Unavailable {
                workers.spawn_semantic(semantic);
            }
            workers.spawn_search();
            workers.spawn_activity();
            workers.spawn_blockers();
        }
        workers
    }

    pub fn set_waker(&self, waker: Waker) {
        let _ = self.waker.set(waker);
    }

    pub fn outbox(&self) -> Outbox {
        self.outbox.clone()
    }

    /// Re-reads the session list for `scope` now.
    pub fn refresh_catalog(&self, scope: SessionScope) {
        let _ = self.catalog.send(CatalogEvent::Scope(scope));
    }

    fn spawn_catalog(
        &self,
        initial: SessionScope,
        events: Receiver<CatalogEvent>,
    ) -> Receiver<Vec<ConversationMeta>> {
        let history = self.history.clone();
        let outbox = self.outbox();
        let changes = Arc::downgrade(&self.catalog);
        let (send, first_listing) = mpsc::channel();
        thread::Builder::new()
            .name("catalog".into())
            .spawn(move || {
                let resolver = catalog::Projects::background(move || {
                    if let Some(changes) = changes.upgrade() {
                        let _ = changes.send(CatalogEvent::Changed);
                    }
                });
                let mut live = catalog::PreviewCache::restore(&history);
                let mut archive = catalog::PreviewCache::default();
                let mut send = Some(send);
                let mut last_save = None::<Instant>;
                let mut scope = initial;
                let mut changed_since: Option<Instant> = None;
                loop {
                    let loaded_at = Instant::now();
                    let previews = match scope {
                        SessionScope::Live => &mut live,
                        SessionScope::Archive => &mut archive,
                    };
                    let entries = catalog::load(&history, &resolver, previews, scope);
                    if let Some(send) = send.take() {
                        let _ = send.send(entries.iter().map(|e| e.meta.clone()).collect());
                    }
                    let stars = crate::state::star_keys(&history);
                    let labels = history.labels().read();
                    let min_interval =
                        CATALOG_MIN_INTERVAL.max(loaded_at.elapsed() * CATALOG_REST_FACTOR);
                    if !outbox.send(Message::Catalog {
                        scope,
                        entries,
                        stars,
                        labels,
                    }) {
                        return;
                    }
                    if scope == SessionScope::Live
                        && last_save.is_none_or(|t| t.elapsed() >= CATALOG_FALLBACK)
                    {
                        let _ = live.save(&history);
                        last_save = Some(Instant::now());
                    }
                    changed_since = changed_since.filter(|at| *at > loaded_at);
                    loop {
                        let wait = match changed_since {
                            Some(_) => min_interval.saturating_sub(loaded_at.elapsed()),
                            None => CATALOG_FALLBACK,
                        };
                        match events.recv_timeout(wait) {
                            Ok(CatalogEvent::Scope(next)) => {
                                scope = next;
                                break;
                            }
                            Ok(CatalogEvent::Changed) => {
                                changed_since.get_or_insert_with(Instant::now);
                            }
                            Err(RecvTimeoutError::Timeout) => break,
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    }
                }
            })
            .expect("spawn catalog worker");
        first_listing
    }

    /// Drops the search index and builds it again from the whole history.
    pub fn rebuild_index(&self) {
        if let Some(rebuild) = &self.rebuild {
            let _ = rebuild.send(());
        }
    }

    fn spawn_index(
        &mut self,
        initial: SessionScope,
        first_listing: Receiver<Vec<ConversationMeta>>,
    ) {
        let (rebuild, rebuilds) = mpsc::channel::<()>();
        self.rebuild = Some(rebuild);
        let history = self.history.clone();
        let outbox = self.outbox();
        let shared = self.index.clone();
        thread::Builder::new()
            .name("search-index".into())
            .spawn(move || {
                let index = match SearchIndex::open_for(&history) {
                    Ok(index) => Arc::new(index),
                    Err(error) => {
                        outbox.send(Message::IndexReady(Err(error.to_string())));
                        return;
                    }
                };
                *shared.lock().unwrap() = Some(index.clone());
                let Ok(listing) = first_listing.recv() else {
                    return;
                };
                let mut first = Some(listing);
                loop {
                    let mut list = |scope| {
                        if scope == initial {
                            if let Some(listing) = first.take() {
                                return listing;
                            }
                        }
                        history.list_sessions_in_scope(scope, None)
                    };
                    let mut sessions = list(SessionScope::Live);
                    sessions.extend(list(SessionScope::Archive));
                    let mut last_progress = Instant::now();
                    let result = index.sync(&history, &sessions, |progress| {
                        if last_progress.elapsed() > Duration::from_millis(200) {
                            last_progress = Instant::now();
                            outbox.send(Message::IndexProgress(progress));
                        }
                    });
                    if !outbox.send(Message::IndexReady(result.map_err(|e| e.to_string()))) {
                        return;
                    }
                    match rebuilds.recv_timeout(INDEX_INTERVAL) {
                        Ok(()) => {
                            if let Err(error) = index.clear() {
                                outbox.send(Message::IndexReady(Err(error.to_string())));
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            })
            .expect("spawn index worker");
    }

    fn spawn_semantic(&mut self, semantic: SemanticSearch) {
        let outbox = self.outbox();
        self.semantic = Some(Arc::new(SemanticWorker::spawn(
            self.history.clone(),
            semantic,
            SEMANTIC_INTERVAL,
            move |event| {
                outbox.send(Message::Semantic(event));
            },
        )));
    }

    /// Turns semantic search on or off, or rebuilds its index; progress and
    /// results arrive as `Message::Semantic`.
    pub fn semantic(&self, request: SemanticRequest) {
        if let Some(worker) = &self.semantic {
            worker.request(request);
        }
    }

    pub(crate) fn spawn_search(&mut self) {
        let (tx, requests) = mpsc::channel::<SearchRequest>();
        self.search = Some(tx);
        let outbox = self.outbox();
        let shared = self.index.clone();
        let semantic = self.semantic.clone();
        let history = self.history.clone();
        thread::Builder::new()
            .name("search".into())
            .spawn(move || {
                let mut next = None;
                loop {
                    let Some(mut request) = next.take().or_else(|| requests.recv().ok()) else {
                        return;
                    };
                    while let Ok(newer) = requests.try_recv() {
                        request = newer;
                    }
                    let handles = semantic.as_ref().and_then(|worker| worker.handles());
                    if let Some(key) = request.similar_to {
                        let hits = handles
                            .and_then(|handles| {
                                handles
                                    .index
                                    .similar(key.harness, &key.id, SEARCH_HITS)
                                    .ok()
                            })
                            .map(semantic::hybrid::meaning_hits)
                            .unwrap_or_default();
                        if !outbox.send(Message::SimilarResults { key, hits }) {
                            return;
                        }
                        continue;
                    }
                    let index = shared.lock().unwrap().clone();
                    let hits = match index {
                        Some(index) => {
                            let mut embedder = handles.as_ref().map(|h| h.embedder.clone());
                            let meaning = handles.as_ref().zip(embedder.as_mut()).map(
                                |(handles, embedder)| Meaning {
                                    index: &handles.index,
                                    embedder,
                                },
                            );
                            let keep = |harness, id: &str| {
                                request.scope.as_ref().is_none_or(|keys| {
                                    keys.contains(&SessionKey {
                                        harness,
                                        id: id.into(),
                                    })
                                })
                            };
                            semantic::hybrid::search(
                                &index,
                                meaning,
                                &request.query,
                                SearchMode::Both,
                                SEARCH_HITS,
                                request.scope.as_ref().map(|_| {
                                    &keep as &dyn Fn(agent_history_lib::Harness, &str) -> bool
                                }),
                            )
                            .unwrap_or_default()
                        }
                        None => Vec::new(),
                    };
                    let query = request.query.clone();
                    if !outbox.send(Message::SearchResults { query, hits }) {
                        return;
                    }
                    if let Some(sessions) = &request.tool_output {
                        next = scan_tool_output(
                            &history,
                            &request.query,
                            sessions,
                            &requests,
                            &outbox,
                        );
                    }
                }
            })
            .expect("spawn search worker");
    }

    fn spawn_activity(&self) {
        let history = Arc::downgrade(&self.history);
        let outbox = self.outbox();
        thread::Builder::new()
            .name("session-activity".into())
            .spawn(move || {
                let mut last = std::collections::HashMap::new();
                while let Some(reader) = history.upgrade() {
                    let mut activity = std::collections::HashMap::new();
                    for live in reader.live_sessions() {
                        let key = SessionKey {
                            harness: live.harness,
                            id: live.id,
                        };
                        activity
                            .entry(key)
                            .and_modify(|previous| {
                                if live.activity > *previous {
                                    *previous = live.activity;
                                }
                            })
                            .or_insert(live.activity);
                    }
                    drop(reader);
                    if activity != last {
                        if !outbox.send(Message::Activity(activity.clone())) {
                            break;
                        }
                        last = activity;
                    }
                    thread::sleep(Duration::from_secs(3));
                }
            })
            .expect("spawn activity worker");
    }

    /// Checks what keeps Sessions from being changed, which can take a
    /// while (an Antigravity family is found by reading its conversations),
    /// for the latest request only: the pointer sweeping across rows asks
    /// for many and waits for none.
    fn spawn_blockers(&mut self) {
        let (tx, requests) = mpsc::channel::<(SessionKey, ConversationMeta)>();
        self.blockers = Some(tx);
        let outbox = self.outbox();
        let history = self.history.clone();
        thread::Builder::new()
            .name("blockers".into())
            .spawn(move || {
                while let Ok(mut request) = requests.recv() {
                    while let Ok(newer) = requests.try_recv() {
                        request = newer;
                    }
                    let (key, meta) = request;
                    let blocker = history.blocker(&meta);
                    if !outbox.send(Message::Blocker { key, blocker }) {
                        return;
                    }
                }
            })
            .expect("spawn blocker worker");
    }

    /// What keeps `meta` from being changed: reported later as
    /// `Message::Blocker`, or answered now when no workers run.
    pub fn check_blocker(
        &self,
        key: SessionKey,
        meta: ConversationMeta,
    ) -> Option<Option<Blocker>> {
        match &self.blockers {
            Some(blockers) => {
                let _ = blockers.send((key, meta));
                None
            }
            None => Some(self.history.blocker(&meta)),
        }
    }

    pub fn search(&self, request: SearchRequest) {
        if let Some(search) = &self.search {
            let _ = search.send(request);
        }
    }

    /// Follows `locator` until another Session is opened. Returns the
    /// generation its messages carry.
    pub fn open(&self, locator: SessionLocator) -> u64 {
        let current = self.tail_generation[0].clone();
        let generation = current.fetch_add(2, Ordering::SeqCst) + 2;
        let history = self.history.clone();
        let outbox = self.outbox();
        let follow = self.follow;
        thread::Builder::new()
            .name("tail".into())
            .spawn(move || {
                let mut tail = match history.tail(&locator) {
                    Ok(tail) => tail,
                    Err(error) => {
                        outbox.send(Message::TranscriptFailed {
                            generation,
                            error: error.to_string(),
                        });
                        return;
                    }
                };
                outbox.send(Message::Transcript {
                    generation,
                    transcript: Arc::new(tail.transcript().clone()),
                    change: TailChange::Reloaded,
                });
                while follow && current.load(Ordering::SeqCst) == generation {
                    thread::sleep(TAIL_INTERVAL);
                    if current.load(Ordering::SeqCst) != generation {
                        return;
                    }
                    match tail.poll(&history) {
                        Ok(TailChange::Unchanged) => {}
                        Ok(change) => {
                            let transcript = Arc::new(tail.transcript().clone());
                            if !outbox.send(Message::Transcript {
                                generation,
                                transcript,
                                change,
                            }) {
                                return;
                            }
                        }
                        Err(error) => {
                            outbox.send(Message::TranscriptFailed {
                                generation,
                                error: error.to_string(),
                            });
                            return;
                        }
                    }
                }
            })
            .expect("spawn tail worker");
        generation
    }

    pub fn swap_tails(&mut self) {
        self.tail_generation.swap(0, 1);
    }

    pub fn close(&self, companion: bool) {
        self.tail_generation[usize::from(companion)].fetch_add(2, Ordering::SeqCst);
    }

    pub fn load_child(
        &self,
        generation: u64,
        call: String,
        parent: agent_history_lib::ConversationMeta,
        child: agent_history_lib::ChildRef,
    ) {
        let history = self.history.clone();
        let outbox = self.outbox();
        thread::spawn(move || {
            let transcript = history
                .child_locator(&parent, &child)
                .ok_or_else(|| "The sub-agent's transcript was not found".to_owned())
                .and_then(|locator| {
                    history
                        .get_transcript_for(&locator)
                        .map_err(|error| error.to_string())
                })
                .map(Arc::new);
            outbox.send(Message::Child {
                generation,
                call,
                transcript,
            });
        });
    }

    pub fn run(&self, work: impl FnOnce(&AgentHistory) -> ActionOutcome + Send + 'static) {
        let history = self.history.clone();
        let outbox = self.outbox();
        thread::spawn(move || {
            let outcome = work(&history);
            outbox.send(Message::ActionDone(outcome));
        });
    }
}

/// Reports changes under the history's roots to the catalog worker.
fn watch(
    roots: &HistoryRoots,
    catalog: Sender<CatalogEvent>,
) -> Option<notify::RecommendedWatcher> {
    use notify::{RecursiveMode, Watcher};
    // agent-history's own data directory changes constantly while the search
    // index builds; of its files only the Stars and Labels describe sessions.
    // The Claude desktop app's sessions also keep VM caches and outputs; only
    // its session records and transcripts describe sessions.
    let data_dir = roots.data_dir.clone();
    let desktop_dir = roots.claude_desktop.clone();
    let describes_sessions = move |path: &std::path::Path| {
        if path.starts_with(&data_dir) {
            return path.file_name().is_some_and(|name| {
                name == agent_history_lib::STARS_FILE || name == agent_history_lib::LABELS_FILE
            });
        }
        if path.starts_with(&desktop_dir) {
            return path
                .extension()
                .is_some_and(|ext| ext == "json" || ext == "jsonl");
        }
        true
    };
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|event| {
            !event.kind.is_access() && event.paths.iter().any(|path| describes_sessions(path))
        }) {
            let _ = catalog.send(CatalogEvent::Changed);
        }
    })
    .ok()?;
    let desktop = agent_history_lib::ClaudeDesktop::at(roots.claude_desktop.clone());
    let directories = [
        roots.claude_projects.clone(),
        roots.codex_home.clone(),
        roots.factory_home.clone(),
        desktop.code_dir(),
        desktop.cowork_dir(),
        roots
            .opencode_db
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_default(),
    ];
    for directory in directories.iter().filter(|dir| dir.is_dir()) {
        let _ = watcher.watch(directory, RecursiveMode::Recursive);
    }
    // `~/.gemini` also holds caches and logs that change constantly; only the
    // conversation files, their annotations and the summaries database
    // describe sessions.
    let antigravity = AntigravityReader::with_home(roots.gemini_home.clone());
    let summaries = antigravity.summaries_db();
    for directory in antigravity
        .conversation_dirs()
        .into_iter()
        .chain(antigravity.annotation_dirs())
        .chain(summaries.parent().map(std::path::Path::to_path_buf))
        .chain([roots.data_dir.clone()])
        .filter(|dir| dir.is_dir())
    {
        let _ = watcher.watch(&directory, RecursiveMode::NonRecursive);
    }
    Some(watcher)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_index_includes_both_scopes_whichever_opens_first() {
        for initial in [SessionScope::Live, SessionScope::Archive] {
            let home = tempfile::tempdir().unwrap();
            let roots = HistoryRoots::under_home(home.path());
            for (root, id) in [
                (roots.claude_projects.clone(), "live"),
                (
                    agent_history_lib::archive_root_dir(&roots.claude_projects),
                    "archive",
                ),
            ] {
                std::fs::create_dir_all(&root).unwrap();
                let record =
                    serde_json::json!({"type":"user","message":{"role":"user","content":id}});
                std::fs::write(root.join(format!("{id}.jsonl")), record.to_string()).unwrap();
            }
            let history = Arc::new(AgentHistory::with_roots(roots.clone()));
            let workers = Workers::start(
                history,
                &roots,
                initial,
                true,
                SemanticSearch::new(&roots.data_dir),
            );
            let mut catalog_ready = false;
            let mut index_ready = false;
            let deadline = Instant::now() + Duration::from_secs(10);
            while !(catalog_ready && index_ready) {
                match workers
                    .inbox
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap()
                {
                    Message::Catalog { scope, entries, .. } => {
                        assert_eq!(scope, initial);
                        assert_eq!(entries.len(), 1);
                        let expected = if scope == SessionScope::Live {
                            "live"
                        } else {
                            "archive"
                        };
                        assert_eq!(entries[0].meta.id, expected);
                        catalog_ready = true;
                    }
                    Message::IndexReady(result) => {
                        assert_eq!(result.unwrap().indexed, 2);
                        index_ready = true;
                    }
                    _ => {}
                }
            }
        }
    }
}
