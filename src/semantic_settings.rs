//! Semantic search in the TUI: the background worker, and the settings
//! modal entry that turns it on, rebuilds it, or removes it.

use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use agent_history_lib::semantic::{
    SemanticEvent, SemanticHandles, SemanticRequest, SemanticWorker,
};
use agent_history_lib::{AgentHistory, HistoryRoots, SemanticSearch, SemanticStatus};

use crate::app::App;
use crate::app_state::{SemanticState, SemanticView};

/// How often an on index looks for new and changed Sessions.
const RESYNC_EVERY: Duration = Duration::from_secs(120);

impl SemanticState {
    pub(crate) fn start(roots: &HistoryRoots) -> Self {
        let history = AgentHistory::with_roots(roots.clone());
        let semantic = SemanticSearch::for_history(&history);
        if semantic.status() == SemanticStatus::Unavailable {
            return Self {
                worker: None,
                events: None,
                view: SemanticView::Unavailable,
                confirm_off: false,
            };
        }
        let view = if semantic.is_on() {
            SemanticView::Embedding { done: 0, total: 0 }
        } else {
            SemanticView::Off
        };
        let (tx, events) = mpsc::channel();
        let worker =
            SemanticWorker::spawn(Arc::new(history), semantic, RESYNC_EVERY, move |event| {
                let _ = tx.send(event);
            });
        Self {
            worker: Some(worker),
            events: Some(events),
            view,
            confirm_off: false,
        }
    }

    /// The loaded index and model, for searches.
    pub(crate) fn handles(&self) -> Option<SemanticHandles> {
        self.worker.as_ref()?.handles()
    }

    /// Applies the worker's news; true when the view changed.
    pub(crate) fn apply_events(&mut self) -> bool {
        let Some(events) = &self.events else {
            return false;
        };
        let mut changed = false;
        while let Ok(event) = events.try_recv() {
            self.view = match event {
                SemanticEvent::Downloading(progress) => SemanticView::Downloading {
                    done: progress.done,
                    total: progress.total,
                },
                SemanticEvent::Embedding(progress) => SemanticView::Embedding {
                    done: progress.done,
                    total: progress.total,
                },
                SemanticEvent::Ready(stats) => SemanticView::Ready {
                    sessions: stats.sessions,
                },
                SemanticEvent::Off => SemanticView::Off,
                SemanticEvent::Failed(error) => SemanticView::Failed(error),
            };
            changed = true;
        }
        changed
    }

    /// The settings modal's line, and what its keys do.
    pub(crate) fn describe(&self) -> (String, &'static str) {
        let megabytes = |bytes: u64| (bytes + 500_000) / 1_000_000;
        match &self.view {
            SemanticView::Unavailable => (
                "Not available in this build".into(),
                "",
            ),
            SemanticView::Off => (
                format!(
                    "Off: finds sessions by meaning, in Swedish and English. Downloads a {} MB model once; runs on this machine",
                    megabytes(SemanticSearch::download_bytes())
                ),
                "Space: turn on",
            ),
            SemanticView::Downloading { done, total } => (
                format!("Downloading the model: {} of {} MB", megabytes(*done), megabytes(*total)),
                "Space: cancel and remove",
            ),
            SemanticView::Embedding { total: 0, .. } => (
                "On, checking for new sessions".into(),
                "Space: turn off  r: rebuild",
            ),
            SemanticView::Embedding { done, total } => (
                format!("On, embedding sessions: {done} of {total}"),
                "Space: turn off  r: rebuild",
            ),
            SemanticView::Ready { sessions } if self.confirm_off => (
                format!("On ({sessions} sessions). Press Space again to delete the model and index"),
                "Space: confirm",
            ),
            SemanticView::Ready { sessions } => (
                format!("On: {sessions} sessions embedded"),
                "Space: turn off  r: rebuild",
            ),
            SemanticView::Failed(error) => (format!("Failed: {error}"), "Space: try again"),
        }
    }
}

impl App {
    /// Space on the settings modal's semantic search line.
    pub(crate) fn toggle_semantic_search(&mut self) {
        let SemanticState {
            worker: Some(worker),
            view,
            confirm_off,
            ..
        } = &mut self.semantic
        else {
            return;
        };
        match view {
            SemanticView::Unavailable => {}
            SemanticView::Off | SemanticView::Failed(_) => {
                *view = SemanticView::Downloading {
                    done: 0,
                    total: SemanticSearch::download_bytes(),
                };
                worker.request(SemanticRequest::TurnOn);
            }
            SemanticView::Ready { .. } if !*confirm_off => *confirm_off = true,
            SemanticView::Ready { .. }
            | SemanticView::Downloading { .. }
            | SemanticView::Embedding { .. } => {
                *confirm_off = false;
                worker.request(SemanticRequest::TurnOff);
            }
        }
    }

    /// `r` on the settings modal's semantic search line.
    pub(crate) fn rebuild_semantic_index(&mut self) {
        if let (Some(worker), SemanticView::Ready { .. } | SemanticView::Embedding { .. }) =
            (&self.semantic.worker, &self.semantic.view)
        {
            worker.request(SemanticRequest::Rebuild);
        }
    }
}
