//! Work that runs off the UI thread. Each worker sends its results to the
//! app's inbox and wakes the window; `App::drain` applies them in `poll`.

use std::path::{Path, PathBuf};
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
    PricingBook, ProjectResolver, SearchHit, SearchIndex, SemanticSearch, SemanticStatus,
    SessionLocator, SessionScope, SyncStats, TailChange, Transcript,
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
    PricingUpdated(PricingBook),
    PricingFailed(String),
    Child {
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
    catalog: Sender<CatalogEvent>,
    _watcher: Option<notify::RecommendedWatcher>,
    _pricing_watcher: Option<notify::RecommendedWatcher>,
    tail_generation: Arc<AtomicU64>,
    search: Option<Sender<SearchRequest>>,
    blockers: Option<Sender<(SessionKey, ConversationMeta)>>,
    rebuild: Option<Sender<()>>,
    index: Arc<Mutex<Option<Arc<SearchIndex>>>>,
    semantic: Option<Arc<SemanticWorker>>,
    /// Whether an open Session keeps following appends after its first read.
    pub follow: bool,
}

fn is_pricing_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    matches!(
        name,
        "pricing.json"
            | "pricing.claude.json"
            | "pricing.codex.json"
            | "pricing.droid.json"
            | "pricing.opencode.json"
            | "pricing.antigravity.json"
    )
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
            catalog: catalog.clone(),
            _watcher: if background {
                watch(roots, catalog)
            } else {
                None
            },
            _pricing_watcher: None,
            tail_generation: Arc::new(AtomicU64::new(0)),
            search: None,
            blockers: None,
            rebuild: None,
            index: Arc::new(Mutex::new(None)),
            semantic: None,
            follow: true,
        };
        if background {
            workers.spawn_catalog(scope, catalog_requests);
            workers.spawn_index();
            if semantic.status() != SemanticStatus::Unavailable {
                workers.spawn_semantic(semantic);
            }
            workers.spawn_search();
            workers.spawn_blockers();
        }
        workers
    }

    pub fn set_waker(&self, waker: Waker) {
        let _ = self.waker.set(waker);
    }

    /// Reloads the pricing layers after a user pricing file changes. The
    /// directory is watched because atomic saves replace files in place.
    pub fn watch_pricing(&mut self, user_dir: PathBuf, app_dir: Option<PathBuf>) {
        use notify::{RecursiveMode, Watcher};

        if let Err(error) = std::fs::create_dir_all(&user_dir) {
            eprintln!(
                "Couldn't watch pricing directory {}: {error}",
                user_dir.display()
            );
            return;
        }
        let (changed, changes) = mpsc::channel();
        let mut watcher =
            match notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if event.is_ok_and(|event| {
                    !event.kind.is_access()
                        && event
                            .paths
                            .iter()
                            .any(|candidate| is_pricing_file(candidate))
                }) {
                    let _ = changed.send(());
                }
            }) {
                Ok(watcher) => watcher,
                Err(error) => {
                    eprintln!(
                        "Couldn't watch pricing directory {}: {error}",
                        user_dir.display()
                    );
                    return;
                }
            };
        if let Err(error) = watcher.watch(&user_dir, RecursiveMode::NonRecursive) {
            eprintln!(
                "Couldn't watch pricing directory {}: {error}",
                user_dir.display()
            );
            return;
        }

        let outbox = self.outbox();
        thread::Builder::new()
            .name("pricing-file".into())
            .spawn(move || {
                while changes.recv().is_ok() {
                    while changes.recv_timeout(Duration::from_millis(100)).is_ok() {}
                    match PricingBook::load(app_dir.as_deref(), &user_dir) {
                        Ok(pricing) => {
                            if !outbox.send(Message::PricingUpdated(pricing)) {
                                return;
                            }
                        }
                        Err(error) => {
                            if !outbox.send(Message::PricingFailed(error)) {
                                return;
                            }
                        }
                    }
                }
            })
            .expect("spawn pricing file worker");
        self._pricing_watcher = Some(watcher);
    }

    pub fn outbox(&self) -> Outbox {
        self.outbox.clone()
    }

    /// Re-reads the session list for `scope` now.
    pub fn refresh_catalog(&self, scope: SessionScope) {
        let _ = self.catalog.send(CatalogEvent::Scope(scope));
    }

    fn spawn_catalog(&self, initial: SessionScope, events: Receiver<CatalogEvent>) {
        let history = self.history.clone();
        let outbox = self.outbox();
        thread::Builder::new()
            .name("catalog".into())
            .spawn(move || {
                let resolver = ProjectResolver::new();
                let mut previews = catalog::PreviewCache::default();
                let mut scope = initial;
                let mut changed_since: Option<Instant> = None;
                loop {
                    let loaded_at = Instant::now();
                    let entries = catalog::load(&history, &resolver, &mut previews, scope);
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
    }

    /// Drops the search index and builds it again from the whole history.
    pub fn rebuild_index(&self) {
        if let Some(rebuild) = &self.rebuild {
            let _ = rebuild.send(());
        }
    }

    fn spawn_index(&mut self) {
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
                loop {
                    let mut sessions = history.list_sessions(None);
                    sessions.extend(history.list_archived_sessions(None));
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
                            semantic::hybrid::search(
                                &index,
                                meaning,
                                &request.query,
                                SearchMode::Both,
                                SEARCH_HITS,
                                None,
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
        let generation = self.tail_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let current = self.tail_generation.clone();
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

    pub fn close(&self) {
        self.tail_generation.fetch_add(1, Ordering::SeqCst);
    }

    pub fn load_child(&self, call: String, locator: SessionLocator) {
        let history = self.history.clone();
        let outbox = self.outbox();
        thread::spawn(move || {
            let transcript = history
                .get_transcript_for(&locator)
                .map(Arc::new)
                .map_err(|error| error.to_string());
            outbox.send(Message::Child { call, transcript });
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
