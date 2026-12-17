//! A background thread that turns semantic search on and off and keeps its
//! index in step with the history, for frontends that stay open: the desktop
//! app and the TUI. It owns the one loaded model and shares it with searches.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::embedder::Embedder;
use super::index::{SemanticIndex, SemanticStats};
use super::model::DownloadProgress;
use super::{SemanticSearch, SemanticStatus};
use crate::error::{HistoryError, Result};
use crate::search::IndexProgress;
use crate::unified::AgentHistory;

/// Progress is reported at most this often.
const PROGRESS_EVERY: Duration = Duration::from_millis(200);
/// Passages embedded per hold of the shared model, so a search waits at
/// most one small batch.
const SHARED_BATCH: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticRequest {
    TurnOn,
    TurnOff,
    Rebuild,
    /// Embed new and changed Sessions now.
    Sync,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SemanticEvent {
    Downloading(DownloadProgress),
    Embedding(IndexProgress),
    /// On and up to date, or as far as another frontend has taken it.
    Ready(SemanticStats),
    Off,
    Failed(String),
}

/// The loaded model, shared between the worker and searches.
#[derive(Clone)]
pub struct SharedEmbedder {
    model: Arc<Mutex<Box<dyn Embedder>>>,
    model_id: String,
    floor: f32,
    cancel: Arc<AtomicBool>,
}

impl SharedEmbedder {
    pub fn new(embedder: Box<dyn Embedder>) -> Self {
        Self {
            model_id: embedder.model_id().to_string(),
            floor: embedder.relevance_floor(),
            model: Arc::new(Mutex::new(embedder)),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl Embedder for SharedEmbedder {
    fn model_id(&self) -> &str {
        &self.model_id
    }

    fn relevance_floor(&self) -> f32 {
        self.floor
    }

    fn embed_passages(&mut self, passages: &[String]) -> Result<Vec<Vec<f32>>> {
        let mut vectors = Vec::with_capacity(passages.len());
        for batch in passages.chunks(SHARED_BATCH) {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(HistoryError::Cancelled);
            }
            vectors.extend(self.model.lock().expect("model").embed_passages(batch)?);
        }
        Ok(vectors)
    }

    fn embed_query(&mut self, query: &str) -> Result<Vec<f32>> {
        self.model.lock().expect("model").embed_query(query)
    }
}

/// What searches need while semantic search is on.
#[derive(Clone)]
pub struct SemanticHandles {
    pub index: Arc<SemanticIndex>,
    pub embedder: SharedEmbedder,
}

pub struct SemanticWorker {
    requests: Sender<SemanticRequest>,
    cancel: Arc<AtomicBool>,
    handles: Arc<Mutex<Option<SemanticHandles>>>,
}

impl SemanticWorker {
    /// Starts the worker. When semantic search is already on it loads the
    /// model and syncs right away, then every `resync_every`.
    pub fn spawn(
        history: Arc<AgentHistory>,
        semantic: SemanticSearch,
        resync_every: Duration,
        events: impl Fn(SemanticEvent) + Send + 'static,
    ) -> Self {
        let (requests, inbox) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let handles: Arc<Mutex<Option<SemanticHandles>>> = Arc::new(Mutex::new(None));
        let worker = Self {
            requests,
            cancel: cancel.clone(),
            handles: handles.clone(),
        };
        thread::Builder::new()
            .name("semantic".into())
            .spawn(move || {
                let job = Job {
                    history,
                    semantic,
                    cancel,
                    handles,
                    events: Box::new(events),
                };
                let mut next = match job.semantic.status() {
                    SemanticStatus::On => Some(SemanticRequest::Sync),
                    _ => {
                        (job.events)(SemanticEvent::Off);
                        None
                    }
                };
                loop {
                    let request = match next.take() {
                        Some(request) => request,
                        None => match inbox.recv_timeout(resync_every) {
                            Ok(request) => request,
                            Err(RecvTimeoutError::Timeout) if job.semantic.is_on() => {
                                SemanticRequest::Sync
                            }
                            Err(RecvTimeoutError::Timeout) => continue,
                            Err(RecvTimeoutError::Disconnected) => return,
                        },
                    };
                    job.cancel.store(false, Ordering::Relaxed);
                    job.run(request);
                }
            })
            .expect("spawn semantic worker");
        worker
    }

    pub fn request(&self, request: SemanticRequest) {
        if request == SemanticRequest::TurnOff {
            self.cancel.store(true, Ordering::Relaxed);
        }
        let _ = self.requests.send(request);
    }

    /// The index and model, while semantic search is on and loaded.
    pub fn handles(&self) -> Option<SemanticHandles> {
        self.handles.lock().expect("semantic handles").clone()
    }
}

struct Job {
    history: Arc<AgentHistory>,
    semantic: SemanticSearch,
    cancel: Arc<AtomicBool>,
    handles: Arc<Mutex<Option<SemanticHandles>>>,
    events: Box<dyn Fn(SemanticEvent) + Send>,
}

impl Job {
    fn run(&self, request: SemanticRequest) {
        let result = match request {
            SemanticRequest::TurnOn => self.turn_on(),
            SemanticRequest::TurnOff => self.turn_off(),
            SemanticRequest::Rebuild => self.rebuild(),
            SemanticRequest::Sync if self.semantic.is_on() => self.sync(),
            SemanticRequest::Sync => Ok(()),
        };
        match result {
            Err(HistoryError::Cancelled) => {}
            Err(error) => (self.events)(SemanticEvent::Failed(error.to_string())),
            Ok(()) => {}
        }
    }

    fn turn_on(&self) -> Result<()> {
        let mut last = Instant::now() - PROGRESS_EVERY;
        self.semantic.install(
            |progress| {
                if last.elapsed() >= PROGRESS_EVERY || progress.done == progress.total {
                    last = Instant::now();
                    (self.events)(SemanticEvent::Downloading(progress));
                }
            },
            &self.cancel,
        )?;
        self.sync()
    }

    fn turn_off(&self) -> Result<()> {
        *self.handles.lock().expect("semantic handles") = None;
        self.semantic.remove()?;
        (self.events)(SemanticEvent::Off);
        Ok(())
    }

    fn rebuild(&self) -> Result<()> {
        self.loaded()?.index.clear()?;
        self.sync()
    }

    fn sync(&self) -> Result<()> {
        let handles = self.loaded()?;
        let mut sessions = self.history.list_sessions(None);
        sessions.extend(self.history.list_archived_sessions(None));
        let mut embedder = handles.embedder.clone();
        embedder.cancel = self.cancel.clone();
        let mut last = Instant::now() - PROGRESS_EVERY;
        handles.index.sync(
            &self.history,
            &sessions,
            &mut embedder,
            |progress| {
                if progress.total > 0 && last.elapsed() >= PROGRESS_EVERY {
                    last = Instant::now();
                    (self.events)(SemanticEvent::Embedding(progress));
                }
            },
            &self.cancel,
        )?;
        (self.events)(SemanticEvent::Ready(handles.index.stats()?));
        Ok(())
    }

    /// The open index and loaded model, loading them the first time.
    fn loaded(&self) -> Result<SemanticHandles> {
        if let Some(handles) = self.handles.lock().expect("semantic handles").clone() {
            return Ok(handles);
        }
        let handles = SemanticHandles {
            index: Arc::new(self.semantic.open_index()?),
            embedder: SharedEmbedder::new(self.semantic.load_embedder()?),
        };
        *self.handles.lock().expect("semantic handles") = Some(handles.clone());
        Ok(handles)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::build_fixture_home;

    fn wait_for(
        events: &mpsc::Receiver<SemanticEvent>,
        wanted: impl Fn(&SemanticEvent) -> bool,
    ) -> SemanticEvent {
        loop {
            let event = events
                .recv_timeout(Duration::from_secs(20))
                .expect("worker event");
            if let SemanticEvent::Failed(error) = &event {
                panic!("worker failed: {error}");
            }
            if wanted(&event) {
                return event;
            }
        }
    }

    #[test]
    fn an_on_index_syncs_at_start_and_off_removes_it() {
        let home = tempfile::tempdir().unwrap();
        let history = Arc::new(AgentHistory::with_roots(
            build_fixture_home(home.path(), 1_765_000_000_000).unwrap(),
        ));
        let semantic = SemanticSearch::with_stand_in_model(history.data_dir());
        let (tx, events) = mpsc::channel();
        let worker = SemanticWorker::spawn(
            history.clone(),
            semantic.clone(),
            Duration::from_secs(3600),
            move |event| {
                let _ = tx.send(event);
            },
        );

        let SemanticEvent::Ready(stats) =
            wait_for(&events, |e| matches!(e, SemanticEvent::Ready(_)))
        else {
            unreachable!()
        };
        assert!(stats.sessions > 0);
        let handles = worker.handles().expect("loaded");
        let mut embedder = handles.embedder.clone();
        let first = &history.list_sessions(None)[0];
        let prompt = history
            .get_transcript_for(&first.locator())
            .unwrap()
            .first_user_text()
            .unwrap()
            .to_string();
        assert!(!handles
            .index
            .search(&mut embedder, &prompt, 3)
            .unwrap()
            .is_empty());

        // Windows can't delete a file that is still open.
        drop((handles, embedder));
        worker.request(SemanticRequest::TurnOff);
        wait_for(&events, |e| *e == SemanticEvent::Off);
        assert!(worker.handles().is_none());
        assert!(!semantic.index_path().exists());
    }
}
