//! Semantic search in the desktop app (ADR 0006): the offer on first start,
//! its Settings section, and "Find similar sessions".

use agent_history_lib::semantic::{SemanticEvent, SemanticRequest};
use agent_history_lib::{SearchHit, SemanticSearch, SemanticStatus};
use rune::TextEdit;
use serde_json::{json, Map, Value};

use crate::catalog::SessionKey;
use crate::state::{App, Palette, PaletteHit};
use crate::workers::SearchRequest;

/// Desktop setting: the first-start offer was answered or dismissed.
pub const PROMPT_DISMISSED: &str = "semantic_prompt_dismissed";

#[derive(Debug, Clone, PartialEq)]
pub enum SemanticView {
    /// This build can't run the model.
    Unavailable,
    Off,
    Downloading {
        done: u64,
        total: u64,
    },
    /// On; new and changed Sessions are being embedded. A `total` of 0 means
    /// it is still checking which.
    Embedding {
        done: usize,
        total: usize,
    },
    Ready {
        sessions: usize,
    },
    Failed(String),
}

impl SemanticView {
    pub fn initial(search: &SemanticSearch) -> Self {
        match search.status() {
            SemanticStatus::Unavailable => Self::Unavailable,
            SemanticStatus::Off => Self::Off,
            SemanticStatus::On => Self::Embedding { done: 0, total: 0 },
        }
    }

    /// Whether searches use meaning, at least for what is embedded so far.
    pub fn is_on(&self) -> bool {
        matches!(self, Self::Embedding { .. } | Self::Ready { .. })
    }

    /// One line for Settings and the search palette.
    pub fn describe(&self) -> String {
        match self {
            Self::Unavailable => "Not available in this build".into(),
            Self::Off => format!(
                "Off · the model is a {} download",
                megabytes(SemanticSearch::download_bytes())
            ),
            Self::Downloading { done, total } => format!(
                "Downloading the model: {} of {}",
                megabytes(*done),
                megabytes(*total)
            ),
            Self::Embedding { total: 0, .. } => "On · checking for new sessions".into(),
            Self::Embedding { done, total } => {
                format!("On · embedding sessions: {done} of {total}")
            }
            Self::Ready { sessions } => format!("On · {sessions} sessions embedded"),
            Self::Failed(error) => format!("Failed: {error}"),
        }
    }

    /// How far a download or embedding run has come, from 0 to 1.
    pub fn progress(&self) -> Option<f32> {
        match self {
            Self::Downloading { done, total } if *total > 0 => Some(*done as f32 / *total as f32),
            Self::Embedding { done, total } if *total > 0 => Some(*done as f32 / *total as f32),
            _ => None,
        }
    }
}

pub fn megabytes(bytes: u64) -> String {
    format!("{} MB", (bytes + 500_000) / 1_000_000)
}

impl App {
    pub fn apply_semantic_event(&mut self, event: SemanticEvent) -> bool {
        self.semantic = match event {
            SemanticEvent::Downloading(progress) => SemanticView::Downloading {
                done: progress.done,
                total: progress.total,
            },
            SemanticEvent::Embedding(progress) => SemanticView::Embedding {
                done: progress.done,
                total: progress.total,
            },
            SemanticEvent::Ready(stats) => {
                if std::mem::take(&mut self.semantic_announce) {
                    self.toast(
                        "Semantic search is on",
                        Some(format!(
                            "{} sessions embedded. Search now also finds sessions by meaning.",
                            stats.sessions
                        )),
                        false,
                    );
                }
                SemanticView::Ready {
                    sessions: stats.sessions,
                }
            }
            SemanticEvent::Off => {
                if std::mem::take(&mut self.semantic_announce) {
                    self.toast(
                        "Semantic search is off",
                        Some("The model and its index are deleted.".into()),
                        false,
                    );
                }
                SemanticView::Off
            }
            SemanticEvent::Failed(error) => {
                self.semantic_announce = false;
                self.toast("Semantic search failed", Some(error.clone()), true);
                SemanticView::Failed(error)
            }
        };
        true
    }

    /// Downloads the model and embeds every Session in the background.
    pub fn turn_on_semantic(&mut self) {
        self.dismiss_semantic_prompt();
        self.semantic = SemanticView::Downloading {
            done: 0,
            total: SemanticSearch::download_bytes(),
        };
        self.semantic_announce = true;
        self.workers.semantic(SemanticRequest::TurnOn);
    }

    /// Hides the first-start offer for good; Settings still has the switch.
    pub fn dismiss_semantic_prompt(&mut self) {
        self.semantic_prompt = false;
        let result = self.settings.update_section(
            crate::state::SETTINGS_SECTION,
            |section: &mut Map<String, Value>| {
                section.insert(PROMPT_DISMISSED.into(), json!(true));
            },
        );
        if let Err(error) = result {
            self.toast("Couldn't save settings", Some(error.to_string()), true);
        }
    }

    /// The first click asks for confirmation; the second deletes the model
    /// and index. A download in progress is cancelled at once.
    pub fn remove_semantic(&mut self) {
        let downloading = matches!(self.semantic, SemanticView::Downloading { .. });
        if !downloading && !self.semantic_confirm_remove {
            self.semantic_confirm_remove = true;
            return;
        }
        self.semantic_confirm_remove = false;
        self.semantic_announce = !downloading;
        self.workers.semantic(SemanticRequest::TurnOff);
    }

    pub fn rebuild_semantic(&mut self) {
        self.semantic_confirm_remove = false;
        self.semantic = SemanticView::Embedding { done: 0, total: 0 };
        self.workers.semantic(SemanticRequest::Rebuild);
    }

    /// Opens the search palette listing the Sessions closest in meaning to
    /// `key`.
    pub fn find_similar(&mut self, key: &SessionKey) {
        let mut edit = TextEdit::new("");
        edit.focused = true;
        self.palette = Some(Palette {
            in_tab: false,
            edit,
            hits: Vec::new(),
            selected: 0,
            suggestions: Vec::new(),
            answered: String::new(),
            scanned: None,
            similar_to: Some(key.clone()),
        });
        self.workers.search(SearchRequest {
            query: String::new(),
            scope: None,
            similar_to: Some(key.clone()),
            tool_output: None,
        });
    }

    pub fn apply_similar_results(&mut self, key: SessionKey, hits: Vec<SearchHit>) -> bool {
        let Some(palette) = &self.palette else {
            return false;
        };
        if palette.similar_to.as_ref() != Some(&key) {
            return false;
        }
        let hits: Vec<PaletteHit> = hits
            .into_iter()
            .filter_map(|hit| {
                let entry = self.catalog.find_id(hit.harness, &hit.id)?;
                (self.matches_project(entry) && entry.key() != key).then(|| PaletteHit {
                    key: entry.key(),
                    snippet: Some((hit.snippet, Vec::new())),
                    by_meaning: true,
                })
            })
            .collect();
        let palette = self.palette.as_mut().expect("checked above");
        palette.hits = hits;
        palette.selected = 0;
        palette.answered = String::new();
        true
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use rune::PopupMenu;

    use super::*;

    fn wait_until(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done(app) {
            assert!(Instant::now() < deadline, "timed out waiting until {what}");
            std::thread::sleep(Duration::from_millis(50));
            app.drain();
        }
    }

    fn first_key(app: &App) -> SessionKey {
        app.catalog
            .entries()
            .find(|entry| entry.title.contains("Fix flaky webhook"))
            .map(|entry| entry.key())
            .expect("the demo has the webhook session")
    }

    fn menu_labels(menu: &PopupMenu) -> String {
        format!("{menu:?}")
    }

    #[test]
    fn dismissing_the_offer_is_remembered_in_settings() {
        let mut app = crate::demo_app(false);
        app.semantic_prompt = true;
        app.dismiss_semantic_prompt();
        assert!(!app.semantic_prompt, "the card closes");
        let saved = app
            .settings
            .section(crate::state::SETTINGS_SECTION)
            .get(PROMPT_DISMISSED)
            .and_then(Value::as_bool);
        assert_eq!(saved, Some(true), "the next start doesn't offer it again");
    }

    #[test]
    fn find_similar_is_offered_only_while_semantic_search_is_on() {
        let mut app = crate::demo_app(false);
        let key = first_key(&app);
        app.semantic = SemanticView::Off;
        let off = menu_labels(&crate::actions::session_menu_for_tests(&app, &key));
        app.semantic = SemanticView::Ready { sessions: 12 };
        let on = menu_labels(&crate::actions::session_menu_for_tests(&app, &key));
        assert!(!off.contains("Find similar sessions"), "hidden when off");
        assert!(on.contains("Find similar sessions"), "shown when on");
    }

    #[test]
    fn remove_asks_once_before_deleting() {
        let mut app = crate::demo_app(false);
        app.semantic = SemanticView::Ready { sessions: 12 };
        app.remove_semantic();
        assert!(app.semantic_confirm_remove, "the first click only asks");
        app.remove_semantic();
        assert!(!app.semantic_confirm_remove, "the second click deletes");
    }

    #[test]
    fn similar_sessions_arrive_from_the_background_index() {
        let mut app = crate::demo_app(true);
        wait_until(&mut app, "the demo history is embedded", |app| {
            matches!(app.semantic, SemanticView::Ready { .. })
        });
        let key = first_key(&app);
        app.find_similar(&key);
        wait_until(&mut app, "similar sessions arrive", |app| {
            app.palette.as_ref().is_some_and(|p| !p.hits.is_empty())
        });
        let palette = app.palette.as_ref().unwrap();
        assert!(
            palette.hits.iter().all(|hit| hit.key != key),
            "a session isn't similar to itself"
        );
        assert!(palette.hits.iter().all(|hit| hit.by_meaning));
    }

    #[test]
    fn searching_merges_word_and_meaning_hits() {
        let mut app = crate::demo_app(true);
        wait_until(&mut app, "both indexes are ready", |app| {
            matches!(app.semantic, SemanticView::Ready { .. })
                && matches!(app.index, crate::state::IndexStatus::Ready)
        });
        app.open_palette();
        if let Some(palette) = &mut app.palette {
            palette.edit = TextEdit::new("flaky test");
        }
        app.update_palette();
        wait_until(&mut app, "meaning hits arrive", |app| {
            app.palette
                .as_ref()
                .is_some_and(|p| p.hits.iter().any(|hit| hit.by_meaning))
        });
        let hits = &app.palette.as_ref().unwrap().hits;
        let first = app.catalog.get(&hits[0].key).unwrap();
        assert!(
            first.title.contains("flaky") && !hits[0].by_meaning,
            "sessions with the words come first and aren't tagged Similar"
        );
    }
}
