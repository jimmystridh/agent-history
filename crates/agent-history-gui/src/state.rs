//! The window's state and everything that changes it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use agent_history_lib::{
    AgentHistory, Blocker, ConversationMeta, FoundBy, Harness, HistoryRoots, IndexProgress,
    LabelBook, Part, SearchHit, SemanticSearch, SessionOperation, SessionScope, Settings,
    TailChange, Transcript,
};
use rune::TextEdit;
use rune_kit::shell::PaneState;
use serde_json::{json, Map, Value};

use crate::blocks::{self, Block, BlockKind};
use crate::catalog::{self, Catalog, Entry, RecentOrder, SessionKey, SidebarItem, SidebarMode};
use crate::labeling::{LabelFilter, LabelMatch, LabelPicker, PaletteQuery};
use crate::semantic::SemanticView;
use crate::workers::{ActionOutcome, Message, SearchRequest, Workers};

/// The sidebar re-sorts only after this long without pointer or keys on it.
pub const SIDEBAR_IDLE_SECONDS: f64 = 2.0;
const TOAST_SECONDS: f64 = 4.0;
/// Failures, and toasts with an Undo button, stay up longer.
const LONG_TOAST_SECONDS: f64 = 10.0;
/// Diffs up to this many changed lines start expanded.
const OPEN_DIFF_LINES: usize = 40;
pub(crate) const SETTINGS_SECTION: &str = "desktop";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    System,
    Light,
    Dark,
}

impl Theme {
    pub const ALL: [Theme; 3] = [Theme::System, Theme::Light, Theme::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    fn setting(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    fn from_setting(value: &str) -> Self {
        match value {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }

    pub fn is_dark(self, system_dark: bool) -> bool {
        match self {
            Self::System => system_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }
}

pub enum ChildState {
    Loading,
    Loaded(Arc<Transcript>),
    Failed(String),
}

#[derive(Default)]
pub struct Split {
    pub other: Option<OpenSession>,
    pub second: bool,
    pub stacked: bool,
    pub offset: f32,
    pub extent: f32,
}

pub struct OpenSession {
    pub key: SessionKey,
    pub meta: ConversationMeta,
    pub pictures: crate::visual::Pictures,
    pub generation: u64,
    pub transcript: Option<Arc<Transcript>>,
    pub blocks: Vec<Block>,
    pub error: Option<String>,
    /// Blocks whose open/closed state differs from their default.
    pub toggled: HashSet<String>,
    pub children: HashMap<String, ChildState>,
}

impl OpenSession {
    pub fn is_expanded(&self, block: &Block) -> bool {
        let default = match (&block.kind, &self.transcript) {
            (BlockKind::Edit(index), Some(transcript)) => transcript.turns[block.turn].parts
                [*index]
                .as_tool_call()
                .is_some_and(|call| {
                    let (added, removed) = call.diff_stats();
                    added + removed <= OPEN_DIFF_LINES
                }),
            _ => false,
        };
        default != self.toggled.contains(&block.key)
    }

    pub fn part(&self, block: &Block, index: usize) -> Option<&Part> {
        self.transcript
            .as_ref()?
            .turns
            .get(block.turn)?
            .parts
            .get(index)
    }
}

pub struct PaletteHit {
    pub key: SessionKey,
    pub snippet: Option<(String, Vec<std::ops::Range<usize>>)>,
    /// Found by meaning only, not by the query's words (ADR 0006).
    pub by_meaning: bool,
}

pub struct ProjectPicker {
    pub edit: TextEdit,
    pub selected: usize,
}

pub struct Palette {
    pub in_tab: bool,
    pub edit: TextEdit,
    pub hits: Vec<PaletteHit>,
    pub selected: usize,
    /// Labels the `label:` word being typed could complete to.
    pub suggestions: Vec<String>,
    /// The query the shown index hits answer.
    pub answered: String,
    /// Sessions read so far, of all, by the tool-output scan for `answered`.
    pub scanned: Option<(usize, usize)>,
    /// Lists the Sessions closest in meaning to this one, until a query is
    /// typed.
    pub similar_to: Option<SessionKey>,
}

pub struct Find {
    pub edit: TextEdit,
    pub matches: Vec<String>,
    pub current: usize,
}

pub enum Dialog {
    Rename { key: SessionKey, edit: TextEdit },
    Repath { key: SessionKey, edit: TextEdit },
    Settings(SettingsForm),
    Shortcuts,
}

pub struct SettingsForm {
    pub commands: Vec<(Harness, TextEdit)>,
    /// Each Label's name as stored, and its name being edited.
    pub labels: Vec<(String, TextEdit)>,
    /// The Label whose delete waits for a second click.
    pub confirm_delete: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub id: u64,
    pub title: String,
    pub detail: Option<String>,
    pub failed: bool,
    pub until: f64,
    pub undo: Option<Undo>,
}

/// What a toast's Undo button does: the reverse of the archive or restore
/// it reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undo {
    pub key: SessionKey,
    pub title: String,
    /// The scope the Session is in now, to find it there.
    pub from: SessionScope,
}

pub enum IndexStatus {
    Starting,
    Building(IndexProgress),
    Ready,
    Failed(String),
}

pub struct App {
    pub workers: Workers,
    pub roots: HistoryRoots,
    pub settings: Settings,
    pub demo: Option<tempfile::TempDir>,
    /// Fixed "now" for demo snapshots; real time otherwise.
    pub fixed_now_ms: Option<i64>,

    pub scope: SessionScope,
    pub catalog: Catalog,
    pub mode: SidebarMode,
    /// What the Recent list goes by; By Project always shows latest activity.
    pub recent_order: RecentOrder,
    pub filter: Option<Harness>,
    pub project_filter: Option<String>,
    pub pinned_projects: std::collections::BTreeSet<String>,
    pub project_picker: Option<ProjectPicker>,
    pub collapsed: HashSet<String>,
    pub sidebar: PaneState,
    pub sidebar_busy_until: f64,
    pub sidebar_hovered: bool,
    pub clock: f64,
    items: Vec<SidebarItem>,

    pub selected: Option<SessionKey>,
    pub split: Split,
    pub tabs: Vec<SessionKey>,
    pub tab_width: f32,
    pub open: Option<OpenSession>,
    pub palette: Option<Palette>,
    pub find: Option<Find>,
    pub dialog: Option<Dialog>,
    pub toasts: Vec<Toast>,
    next_toast: u64,
    pub stars: HashSet<SessionKey>,
    pub labels: LabelBook,
    /// How many Sessions in the list have each Label.
    pub label_counts: HashMap<String, usize>,
    pub label_filter: LabelFilter,
    /// Whether the sidebar's Labels section is expanded.
    pub labels_open: bool,
    pub label_picker: Option<LabelPicker>,
    /// The row under the pointer, and the app that has it open, if any.
    /// What keeps each Session from being changed, as last checked.
    pub activity: HashMap<SessionKey, agent_history_lib::Activity>,
    pub blockers: HashMap<SessionKey, Option<Blocker>>,
    pub theme: Theme,
    /// Whether search also reads Tool call output (ADR 0004: opt-in).
    pub search_tool_output: bool,
    pub index: IndexStatus,
    /// Where semantic search keeps its model and index (ADR 0006).
    pub semantic_search: SemanticSearch,
    pub semantic: SemanticView,
    /// The first-start card offering semantic search.
    pub semantic_prompt: bool,
    /// Remove was clicked once in Settings; the next click deletes.
    pub semantic_confirm_remove: bool,
    /// Turned on from this window: say so once it's ready.
    pub semantic_announce: bool,
    /// Session to select once a refreshed list contains it.
    pending_select: Option<SessionKey>,
}

impl App {
    pub fn new(
        roots: HistoryRoots,
        demo: Option<tempfile::TempDir>,
        fixed_now_ms: Option<i64>,
        background: bool,
    ) -> Self {
        let settings = match &demo {
            Some(dir) => Settings::at(dir.path().join("config.json")),
            None => Settings::discover(),
        };
        let section = settings.section(SETTINGS_SECTION);
        let text = |name: &str| {
            section
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let filter = Harness::all()
            .iter()
            .copied()
            .find(|h| h.badge() == text("harness_filter"));
        let history = Arc::new(AgentHistory::with_roots(roots.clone()));
        let semantic_search = match &demo {
            Some(_) => SemanticSearch::with_stand_in_model(history.data_dir()),
            None => SemanticSearch::for_history(&history),
        };
        let semantic = SemanticView::initial(&semantic_search);
        let semantic_prompt = semantic == SemanticView::Off
            && !section
                .get(crate::semantic::PROMPT_DISMISSED)
                .and_then(Value::as_bool)
                .unwrap_or(false);
        let scope = SessionScope::Live;
        let mode = SidebarMode::from_setting(&text("sidebar_mode"));
        let recent_order = RecentOrder::from_setting(&text("recent_order"));
        let stars = star_keys(&history);
        let labels = history.labels().read();
        let label_filter = LabelFilter {
            names: section
                .get("label_filter")
                .and_then(Value::as_array)
                .map(|names| {
                    names
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|name| labels.label(name).is_some())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            matching: LabelMatch::from_setting(&text("label_match")),
        };
        let project_filter = section
            .get("project_filter")
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty())
            .map(str::to_owned);
        let pinned_projects = section
            .get("pinned_projects")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let labels_open = section
            .get("labels_open")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        Self {
            workers: Workers::start(history, &roots, scope, background, semantic_search.clone()),
            roots,
            settings,
            demo,
            fixed_now_ms,
            scope,
            catalog: Catalog::ordered_by(order_for(mode, recent_order)),
            mode,
            recent_order,
            filter,
            project_filter,
            pinned_projects,
            project_picker: None,
            collapsed: HashSet::new(),
            sidebar: PaneState::new(300.0).range(220.0, 520.0),
            sidebar_busy_until: 0.0,
            sidebar_hovered: false,
            clock: 0.0,
            items: Vec::new(),
            selected: None,
            split: Split::default(),
            tabs: Vec::new(),
            tab_width: 900.,
            open: None,
            palette: None,
            find: None,
            dialog: None,
            toasts: Vec::new(),
            next_toast: 0,
            stars,
            labels,
            label_counts: HashMap::new(),
            label_filter,
            labels_open,
            label_picker: None,
            activity: HashMap::new(),
            blockers: HashMap::new(),
            theme: Theme::from_setting(&text("theme")),
            search_tool_output: section
                .get("search_tool_output")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            index: IndexStatus::Starting,
            semantic_search,
            semantic,
            semantic_prompt,
            semantic_confirm_remove: false,
            semantic_announce: false,
            pending_select: None,
        }
    }

    pub fn history(&self) -> &AgentHistory {
        &self.workers.history
    }

    pub fn now_ms(&self) -> i64 {
        self.fixed_now_ms
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis())
    }

    /// Loads the list and opens the newest Session on this thread, for
    /// deterministic demo snapshots.
    pub fn load_now(&mut self) {
        let entries = catalog::load(
            self.history(),
            &catalog::Projects::default(),
            &mut catalog::PreviewCache::default(),
            self.scope,
        );
        self.catalog.merge(entries);
        self.rebuild_items();
        if let Some(first) = self.first_visible() {
            self.select(first);
            let history = self.workers.history.clone();
            if let Some(open) = &mut self.open {
                match history.get_transcript_for(&open.meta.locator()) {
                    Ok(transcript) => {
                        open.blocks = blocks::blocks(&transcript);
                        open.transcript = Some(Arc::new(transcript));
                    }
                    Err(error) => open.error = Some(error.to_string()),
                }
            }
        }
    }

    /// Re-reads the session list in place of the catalog worker, which
    /// headless tests run without.
    #[cfg(test)]
    pub fn reload_catalog_now(&mut self) {
        let entries = catalog::load(
            self.history(),
            &catalog::Projects::default(),
            &mut catalog::PreviewCache::default(),
            self.scope,
        );
        let stars = star_keys(self.history());
        let labels = self.history().labels().read();
        self.apply(Message::Catalog {
            scope: self.scope,
            entries,
            stars,
            labels,
        });
    }

    // ----- background results -----

    /// Applies everything the workers sent. Returns whether state changed.
    pub fn drain(&mut self) -> bool {
        let mut changed = false;
        while let Ok(message) = self.workers.inbox.try_recv() {
            changed |= self.apply(message);
        }
        changed
    }

    fn apply(&mut self, message: Message) -> bool {
        match message {
            Message::Picture(generation, path, bitmap) => {
                let Some(open) = self.pane_generation(generation) else {
                    return false;
                };
                open.pictures.finish(path, bitmap);
                true
            }
            Message::Activity(activity) => {
                self.activity = activity;
                true
            }
            Message::Catalog {
                scope,
                entries,
                stars,
                labels,
            } => {
                if scope != self.scope {
                    return false;
                }
                let stars_changed = stars != self.stars;
                self.stars = stars;
                let stars_changed = self.set_labels(labels) | stars_changed;
                let first_load = !self.catalog.is_loaded();
                let selected_at = self.selected_position();
                let changed = self.catalog.merge(entries);
                if first_load || !self.sidebar_is_busy() {
                    self.catalog.resort();
                }
                if changed || first_load || stars_changed {
                    self.rebuild_items();
                }
                self.refresh_open_meta();
                if self
                    .selected
                    .as_ref()
                    .is_some_and(|key| self.catalog.get(key).is_none())
                {
                    self.select_in_place_of_gone(selected_at);
                }
                if let Some(key) = self.pending_select.take() {
                    if self.catalog.get(&key).is_some() {
                        self.select(key);
                    } else {
                        self.pending_select = Some(key);
                    }
                } else if self.selected.is_none() {
                    if let Some(first) = self.first_visible() {
                        self.select(first);
                    }
                }
                changed || first_load
            }
            Message::Transcript {
                generation,
                transcript,
                change,
            } => {
                let Some(open) = self.pane_generation(generation) else {
                    return false;
                };
                if change == TailChange::Unchanged {
                    return false;
                }
                open.blocks = blocks::blocks(&transcript);
                open.transcript = Some(transcript);
                open.error = None;
                self.refresh_find();
                true
            }
            Message::TranscriptFailed { generation, error } => {
                match self.pane_generation(generation) {
                    Some(open) => {
                        open.error = Some(error);
                        true
                    }
                    None => false,
                }
            }
            Message::Child {
                generation,
                call,
                transcript,
            } => {
                let Some(open) = self.pane_generation(generation) else {
                    return false;
                };
                let state = match transcript {
                    Ok(transcript) => ChildState::Loaded(transcript),
                    Err(error) => ChildState::Failed(error),
                };
                open.children.insert(call, state);
                true
            }
            Message::IndexProgress(progress) => {
                self.index = IndexStatus::Building(progress);
                true
            }
            Message::IndexReady(result) => {
                let was_ready = matches!(self.index, IndexStatus::Ready);
                self.index = match result {
                    Ok(_) => IndexStatus::Ready,
                    Err(error) => IndexStatus::Failed(error),
                };
                if !was_ready && self.palette.is_some() {
                    self.update_palette();
                }
                true
            }
            Message::SearchResults { query, hits } => self.apply_search_results(query, hits),
            Message::SimilarResults { key, hits } => self.apply_similar_results(key, hits),
            Message::Semantic(event) => self.apply_semantic_event(event),
            Message::ToolOutputScan {
                query,
                scanned,
                total,
            } => match &mut self.palette {
                Some(palette) if PaletteQuery::parse(&palette.edit.text).text == query => {
                    palette.scanned = Some((scanned, total));
                    true
                }
                _ => false,
            },
            Message::Blocker { key, blocker } => {
                self.blockers.insert(key, blocker) != Some(blocker)
            }
            Message::ActionDone(outcome) => {
                self.toast(&outcome.message, outcome.detail.clone(), outcome.failed);
                if let (Some(undo), Some(toast)) = (&outcome.undo, self.toasts.last_mut()) {
                    toast.undo = Some(undo.clone());
                    toast.until = self.clock + LONG_TOAST_SECONDS;
                }
                if outcome.refresh {
                    self.workers.refresh_catalog(self.scope);
                }
                if let Some(key) = outcome.select {
                    self.pending_select = Some(key);
                }
                true
            }
        }
    }

    fn refresh_open_meta(&mut self) {
        self.tabs.retain(|key| self.catalog.get(key).is_some());
        if self.tabs.len() < 2 {
            self.tabs.clear();
        }
        if self
            .split
            .other
            .as_ref()
            .is_some_and(|o| self.catalog.get(&o.key).is_none())
        {
            self.close_split();
        } else if self.split.other.is_some()
            && self
                .open
                .as_ref()
                .is_some_and(|o| self.catalog.get(&o.key).is_none())
        {
            self.focus_other();
            self.close_split();
        }
        for open in self.open.iter_mut().chain(&mut self.split.other) {
            if let Some(entry) = self.catalog.get(&open.key) {
                open.meta = entry.meta.clone();
            }
        }
    }

    // ----- sidebar -----

    pub fn items(&self) -> &[SidebarItem] {
        &self.items
    }

    pub fn matches_project(&self, entry: &Entry) -> bool {
        self.project_filter
            .as_deref()
            .is_none_or(|key| entry.project_key() == key)
    }

    fn matches_search(&self, entry: &Entry, query: &PaletteQuery) -> bool {
        self.matches_project(entry)
            && self.filter.is_none_or(|h| entry.meta.harness == h)
            && query.keeps(&self.labels, entry)
    }

    pub fn filter_project(&mut self, project: Option<String>) {
        if let Some(key) = &project {
            self.collapsed.remove(key);
        }
        self.project_picker = None;
        self.project_filter = project;
        self.save_view_settings();
        self.rebuild_items();
        if self.first_visible().is_none() && self.project_filter.is_some() {
            if let Some(SidebarItem::Group { key, .. }) = self.items.first() {
                self.collapsed.remove(key);
                self.rebuild_items();
            }
        }
        if self.selected_position().is_none() {
            if let Some(first) = self.first_visible() {
                self.select(first);
            }
        }
    }

    pub fn rebuild_items(&mut self) {
        let (harness, labels, filter) = (self.filter, &self.labels, &self.label_filter);
        let keep = |entry: &Entry| {
            self.matches_project(entry)
                && harness.is_none_or(|h| entry.meta.harness == h)
                && filter.keeps(labels, entry)
        };
        self.items = self.catalog.items(
            self.mode,
            &keep,
            &self.collapsed,
            self.now_ms(),
            (self.scope == SessionScope::Live).then_some(&self.stars),
        );
        let mut counts = HashMap::new();
        for entry in self.catalog.entries().filter(|e| self.matches_project(e)) {
            for label in labels.of(entry.meta.harness, &entry.meta.id) {
                *counts.entry(label.name.clone()).or_insert(0) += 1;
            }
        }
        self.label_counts = counts;
    }

    fn session_keys(&self) -> impl Iterator<Item = &SessionKey> {
        self.items.iter().filter_map(|item| match item {
            SidebarItem::Session(key) => Some(key),
            SidebarItem::Group { .. } => None,
        })
    }

    fn selected_position(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.session_keys().position(|key| key == selected)
    }

    /// The selected Session left the list (archived, restored or deleted,
    /// here or elsewhere): open the row that took its place, or nothing.
    fn select_in_place_of_gone(&mut self, position: Option<usize>) {
        let keys: Vec<SessionKey> = self.session_keys().cloned().collect();
        let replacement = position
            .and_then(|at| keys.get(at.min(keys.len().saturating_sub(1))))
            .or(keys.first())
            .cloned();
        match replacement {
            Some(key) => self.select(key),
            None => {
                self.workers.close(false);
                self.find = None;
                self.selected = None;
                self.open = None;
            }
        }
    }

    pub(crate) fn first_visible(&self) -> Option<SessionKey> {
        Catalog::neighbour(self.items(), None, true)
    }

    pub fn sidebar_is_busy(&self) -> bool {
        self.sidebar_hovered || self.clock < self.sidebar_busy_until
    }

    pub fn hover_sidebar(&mut self, inside: bool, clock: f64) {
        self.sidebar_hovered = inside;
        self.touch_sidebar(clock);
    }

    pub fn touch_sidebar(&mut self, clock: f64) {
        self.clock = clock;
        self.sidebar_busy_until = clock + SIDEBAR_IDLE_SECONDS;
    }

    /// Re-sorts the sidebar if it has been idle long enough. Returns whether rows moved.
    pub fn tick(&mut self, clock: f64) -> bool {
        self.clock = clock;
        let mut changed = false;
        if !self.sidebar_is_busy() && self.catalog.needs_resort() {
            self.catalog.resort();
            self.rebuild_items();
            changed = true;
        }
        let before = self.toasts.len();
        self.toasts.retain(|toast| toast.until > clock);
        changed | (self.toasts.len() != before)
    }

    pub fn set_mode(&mut self, mode: SidebarMode) {
        self.mode = mode;
        self.apply_order();
    }

    pub fn set_recent_order(&mut self, order: RecentOrder) {
        self.recent_order = order;
        self.apply_order();
    }

    fn apply_order(&mut self) {
        self.catalog
            .set_order_by(order_for(self.mode, self.recent_order));
        self.rebuild_items();
        self.save_view_settings();
    }

    pub fn set_filter(&mut self, filter: Option<Harness>) {
        self.filter = filter;
        self.rebuild_items();
        self.save_view_settings();
    }

    pub fn set_scope(&mut self, scope: SessionScope) {
        if self.scope == scope {
            return;
        }
        self.scope = scope;
        self.catalog = Catalog::ordered_by(order_for(self.mode, self.recent_order));
        self.items.clear();
        self.selected = None;
        self.open = None;
        self.workers.close(false);
        self.close_split();
        self.tabs.clear();
        self.find = None;
        self.workers.refresh_catalog(scope);
    }

    pub fn toggle_group(&mut self, key: &str) {
        if !self.collapsed.remove(key) {
            self.collapsed.insert(key.to_string());
        }
        self.rebuild_items();
    }

    fn pane_generation(&mut self, generation: u64) -> Option<&mut OpenSession> {
        self.open
            .iter_mut()
            .chain(&mut self.split.other)
            .find(|o| o.generation == generation)
    }

    pub fn row_target(&self, open: &OpenSession, block: &str) -> String {
        if self.split.other.is_some() {
            format!("pane/{}/{block}", open.generation)
        } else {
            block.to_owned()
        }
    }

    pub fn find_target(&self, block: &str) -> Option<String> {
        Some(self.row_target(self.open.as_ref()?, block))
    }

    pub fn pane(&self, second: bool) -> Option<&OpenSession> {
        if self.split.second == second {
            self.open.as_ref()
        } else {
            self.split.other.as_ref()
        }
    }

    pub fn focus_other(&mut self) {
        if self.split.other.is_none() {
            return;
        }
        self.workers.swap_tails();
        std::mem::swap(&mut self.open, &mut self.split.other);
        self.selected = self.open.as_ref().map(|o| o.key.clone());
        if !self.tabs.is_empty() {
            self.keep_tab();
        }
        self.split.second = !self.split.second;
        self.find = None;
        if let Some(key) = self.selected.clone() {
            self.check_blocker(&key);
        }
    }

    pub fn close_split(&mut self) {
        self.workers.close(true);
        self.split = Split::default();
    }

    pub fn toggle_split(&mut self, stacked: bool) {
        if self.split.other.is_some() {
            if self.split.stacked == stacked {
                self.close_split();
            } else {
                self.split.stacked = stacked;
                self.split.offset = 0.;
            }
            return;
        }
        let Some(current) = &self.selected else {
            return;
        };
        let next = Catalog::neighbour(self.items(), Some(current), true)
            .filter(|k| k != current)
            .or_else(|| Catalog::neighbour(self.items(), Some(current), false))
            .filter(|k| k != current);
        let Some(next) = next else {
            self.toast("Open another session to split the view", None, false);
            return;
        };
        self.split.stacked = stacked;
        self.compare_with(next);
    }

    pub fn compare_with(&mut self, key: SessionKey) {
        if self.selected.as_ref() == Some(&key) {
            self.toggle_split(self.split.stacked);
        } else if self.selected.is_none() || self.split.other.as_ref().is_some_and(|o| o.key == key)
        {
            self.select(key);
        } else if self.catalog.get(&key).is_some() {
            if self.split.other.is_some() {
                self.workers.close(true);
            }
            self.split.other = self.open.take();
            self.workers.swap_tails();
            self.split.second = true;
            self.select(key);
        }
    }

    pub fn select(&mut self, key: SessionKey) {
        if self.split.other.as_ref().is_some_and(|o| o.key == key) {
            self.focus_other();
            return;
        }
        if self.selected.as_ref() == Some(&key) && self.open.is_some() {
            return;
        }
        let Some(entry) = self.catalog.get(&key) else {
            return;
        };
        let meta = entry.meta.clone();
        self.check_blocker(&key);
        let generation = self.workers.open(meta.locator());
        self.find = None;
        self.open = Some(OpenSession {
            key: key.clone(),
            meta,
            pictures: Default::default(),
            generation,
            transcript: None,
            blocks: Vec::new(),
            error: None,
            toggled: HashSet::new(),
            children: HashMap::new(),
        });
        self.selected = Some(key);
        if !self.tabs.is_empty() {
            self.keep_tab();
        }
    }

    pub fn select_neighbour(&mut self, forward: bool) -> Option<SessionKey> {
        let next = Catalog::neighbour(self.items(), self.selected.as_ref(), forward)?;
        self.select(next.clone());
        Some(next)
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        self.catalog.get(self.selected.as_ref()?)
    }

    // ----- transcript -----

    pub fn toggle_block(&mut self, key: &str) {
        let Some(open) = &mut self.open else { return };
        if !open.toggled.remove(key) {
            open.toggled.insert(key.to_string());
        }
    }

    /// Opens or closes a sub-agent row, loading its Child Session the first time.
    pub fn toggle_child(&mut self, block_key: &str, turn: usize, part: usize) {
        self.toggle_block(block_key);
        let Some(open) = &mut self.open else { return };
        let Some(call) = open
            .transcript
            .as_ref()
            .and_then(|t| t.turns.get(turn))
            .and_then(|turn| turn.parts.get(part))
            .and_then(Part::as_tool_call)
        else {
            return;
        };
        if open.children.contains_key(&call.key) {
            return;
        }
        let Some(child) = &call.child else { return };
        open.children.insert(call.key.clone(), ChildState::Loading);
        self.workers.load_child(
            open.generation,
            call.key.clone(),
            open.meta.clone(),
            child.clone(),
        );
    }

    // ----- find -----

    pub fn open_find(&mut self) {
        if self.find.is_none() {
            let mut edit = TextEdit::new("");
            edit.focused = true;
            self.find = Some(Find {
                edit,
                matches: Vec::new(),
                current: 0,
            });
        }
    }

    pub fn refresh_find(&mut self) {
        let (Some(find), Some(open)) = (&mut self.find, &self.open) else {
            return;
        };
        let query = find.edit.text.trim().to_lowercase();
        find.matches = if query.is_empty() {
            Vec::new()
        } else {
            open.blocks
                .iter()
                .filter(|block| block_text(open, block).to_lowercase().contains(&query))
                .map(|block| block.key.clone())
                .collect()
        };
        find.current = find.current.min(find.matches.len().saturating_sub(1));
    }

    pub fn step_find(&mut self, forward: bool) -> Option<String> {
        let find = self.find.as_mut()?;
        if find.matches.is_empty() {
            return None;
        }
        let len = find.matches.len();
        find.current = if forward {
            (find.current + 1) % len
        } else {
            (find.current + len - 1) % len
        };
        Some(find.matches[find.current].clone())
    }

    pub fn current_find_match(&self) -> Option<&str> {
        let find = self.find.as_ref()?;
        find.matches.get(find.current).map(String::as_str)
    }

    // ----- search palette -----

    pub fn open_tab_picker(&mut self) {
        self.open_palette();
        if let Some(p) = &mut self.palette {
            p.in_tab = true;
        }
    }

    pub fn open_palette(&mut self) {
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
            similar_to: None,
        });
        self.update_palette();
    }

    pub fn update_palette(&mut self) {
        let Some(palette) = &self.palette else { return };
        if palette.similar_to.is_some() && palette.edit.text.is_empty() {
            return;
        }
        let parsed = PaletteQuery::parse(&palette.edit.text);
        let query = parsed.text.clone();
        let title_hits = self.title_hits(&parsed);
        let suggestions = parsed
            .partial
            .as_ref()
            .map(|partial| {
                self.labels
                    .labels()
                    .iter()
                    .filter(|label| label.name.starts_with(partial.as_str()))
                    .filter(|label| label.name != *partial)
                    .map(|label| label.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        if let Some(palette) = &mut self.palette {
            palette.hits = title_hits;
            palette.suggestions = suggestions;
            palette.selected = 0;
            palette.scanned = None;
            palette.similar_to = None;
        }
        if query.chars().count() >= 3 {
            let tool_output = self.search_tool_output.then(|| {
                let sessions = self
                    .catalog
                    .entries()
                    .filter(|entry| self.matches_search(entry, &parsed))
                    .map(|entry| entry.meta.clone())
                    .collect();
                Arc::new(sessions)
            });
            let scope = self.project_filter.as_ref().map(|_| {
                self.catalog
                    .entries()
                    .filter(|entry| self.matches_search(entry, &parsed))
                    .map(Entry::key)
                    .collect()
            });
            self.workers.search(SearchRequest {
                query,
                scope,
                similar_to: None,
                tool_output,
            });
        }
    }

    /// Sessions whose title or Project contains the query, led by any whose
    /// id contains it when the query looks like a Session id.
    fn title_hits(&self, query: &PaletteQuery) -> Vec<PaletteHit> {
        let needle = query.text.trim().to_lowercase();
        let by_id = agent_history_lib::looks_like_session_id(&needle);
        let id_match = |entry: &Entry| -> Option<(String, Vec<std::ops::Range<usize>>)> {
            let at = by_id.then(|| entry.meta.id.to_lowercase().find(&needle))??;
            let label = "Session id ";
            let start = label.len() + at;
            let matched = start..start + needle.len();
            Some((format!("{label}{}", entry.meta.id), vec![matched]))
        };
        let mut hits: Vec<PaletteHit> = self
            .catalog
            .entries()
            .filter(|entry| self.matches_search(entry, query))
            .filter_map(|entry| {
                let snippet = id_match(entry);
                let matches = needle.is_empty()
                    || snippet.is_some()
                    || entry.title.to_lowercase().contains(&needle)
                    || entry.project.name().to_lowercase().contains(&needle);
                matches.then(|| PaletteHit {
                    key: entry.key(),
                    snippet,
                    by_meaning: false,
                })
            })
            .take(if needle.is_empty() { 12 } else { 50 })
            .collect();
        hits.sort_by_key(|hit| hit.snippet.is_none());
        hits
    }

    pub fn apply_search_results(&mut self, query: String, hits: Vec<SearchHit>) -> bool {
        let Some(palette) = &self.palette else {
            return false;
        };
        let parsed = PaletteQuery::parse(&palette.edit.text);
        if parsed.text != query {
            return false;
        }
        let mut seen: HashSet<SessionKey> =
            palette.hits.iter().map(|hit| hit.key.clone()).collect();
        let content_hits: Vec<PaletteHit> = hits
            .into_iter()
            .filter_map(|hit| {
                let entry = self.catalog.find_id(hit.harness, &hit.id)?;
                if !self.matches_search(entry, &parsed) {
                    return None;
                }
                let key = entry.key();
                seen.insert(key.clone()).then_some(PaletteHit {
                    key,
                    snippet: Some((hit.snippet, hit.matches)),
                    by_meaning: hit.found_by == FoundBy::Meaning,
                })
            })
            .collect();
        let palette = self.palette.as_mut().expect("checked above");
        palette.hits.extend(content_hits);
        palette.answered = query;
        true
    }

    pub fn pick_palette(&mut self, index: usize) -> Option<SessionKey> {
        let palette = self.palette.take()?;
        let key = palette.hits.into_iter().nth(index)?.key;
        if self.filter.is_some_and(|h| h != key.harness) {
            self.filter = None;
        }
        let hidden_by_labels = self
            .catalog
            .get(&key)
            .is_some_and(|entry| !self.label_filter.keeps(&self.labels, entry));
        if hidden_by_labels {
            self.label_filter.names.clear();
        }
        self.collapsed
            .remove(&self.catalog.get(&key).map(group_key_of).unwrap_or_default());
        self.rebuild_items();
        if palette.in_tab {
            self.open_tab(key.clone());
        } else {
            self.select(key.clone());
        }
        Some(key)
    }

    // ----- toasts -----

    pub fn toast(&mut self, title: &str, detail: Option<String>, failed: bool) {
        self.next_toast += 1;
        self.toasts.push(Toast {
            id: self.next_toast,
            title: title.to_string(),
            detail,
            failed,
            until: self.clock
                + if failed {
                    LONG_TOAST_SECONDS
                } else {
                    TOAST_SECONDS
                },
            undo: None,
        });
    }

    /// The Undo toast `id` offers, or the newest one's, taken off its toast.
    pub fn take_undo(&mut self, id: Option<u64>) -> Option<Undo> {
        let toast = self
            .toasts
            .iter_mut()
            .rev()
            .find(|t| t.undo.is_some() && id.is_none_or(|id| t.id == id))?;
        toast.until = self.clock;
        toast.undo.take()
    }

    // ----- stars -----

    pub fn is_starred(&self, key: &SessionKey) -> bool {
        self.stars.contains(key)
    }

    pub fn toggle_star(&mut self, key: &SessionKey) {
        let starred = !self.is_starred(key);
        match self.history().stars().set(key.harness, &key.id, starred) {
            Ok(()) => {
                if starred {
                    self.stars.insert(key.clone());
                } else {
                    self.stars.remove(key);
                }
                self.rebuild_items();
            }
            Err(error) => self.toast("Couldn't change the star", Some(error.to_string()), true),
        }
    }

    /// Starts checking what keeps the row under the pointer from being
    /// changed, off the UI thread so the hover follows the pointer at once.
    pub fn hover_row(&mut self, key: &SessionKey, inside: bool) {
        if inside {
            self.check_blocker(key);
        }
    }

    fn check_blocker(&mut self, key: &SessionKey) {
        let Some(entry) = self.catalog.get(key) else {
            return;
        };
        if let Some(blocker) = self.workers.check_blocker(key.clone(), entry.meta.clone()) {
            self.blockers.insert(key.clone(), blocker);
        }
    }

    /// What keeps `key` from being changed, as last checked: when the
    /// pointer arrived on its row or it was opened.
    pub fn blocker(&self, key: &SessionKey) -> Option<Blocker> {
        self.blockers.get(key).copied().flatten()
    }

    // ----- settings -----

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        self.save_view_settings();
    }

    pub(crate) fn save_view_settings(&mut self) {
        let mode = self.mode.setting();
        let recent_order = self.recent_order.setting();
        let filter = self.filter.map(Harness::badge).unwrap_or("all");
        let theme = self.theme.setting();
        let search_tool_output = self.search_tool_output;
        let label_filter = self.label_filter.names.clone();
        let label_match = self.label_filter.matching.setting();
        let labels_open = self.labels_open;
        let result =
            self.settings
                .update_section(SETTINGS_SECTION, |section: &mut Map<String, Value>| {
                    section.insert("sidebar_mode".into(), json!(mode));
                    section.insert("recent_order".into(), json!(recent_order));
                    section.insert("harness_filter".into(), json!(filter));
                    section.insert("project_filter".into(), json!(self.project_filter));
                    section.insert("pinned_projects".into(), json!(self.pinned_projects));
                    section.insert("theme".into(), json!(theme));
                    section.insert("search_tool_output".into(), json!(search_tool_output));
                    section.insert("label_filter".into(), json!(label_filter));
                    section.insert("label_match".into(), json!(label_match));
                    section.insert("labels_open".into(), json!(labels_open));
                });
        if let Err(error) = result {
            self.toast("Couldn't save settings", Some(error.to_string()), true);
        }
    }

    pub fn open_settings(&mut self) {
        let commands = Harness::all()
            .iter()
            .map(|&harness| {
                (
                    harness,
                    TextEdit::new(self.settings.harness_command(harness)),
                )
            })
            .collect();
        self.dialog = Some(Dialog::Settings(SettingsForm {
            commands,
            labels: self.label_edits(),
            confirm_delete: None,
        }));
    }

    pub fn save_harness_command(&mut self, harness: Harness) {
        let Some(Dialog::Settings(form)) = &self.dialog else {
            return;
        };
        let Some((_, edit)) = form.commands.iter().find(|(h, _)| *h == harness) else {
            return;
        };
        let command = edit.text.trim().to_string();
        if command.is_empty() {
            return;
        }
        if let Err(error) = self.settings.set_harness_command(harness, &command) {
            self.toast("Couldn't save settings", Some(error.to_string()), true);
        }
    }

    pub fn toggle_tool_output_search(&mut self) {
        self.search_tool_output = !self.search_tool_output;
        self.save_view_settings();
    }

    pub fn rebuild_index(&mut self) {
        self.index = IndexStatus::Starting;
        self.workers.rebuild_index();
    }

    /// `path` for display: under the home directory as `~/…` (the fixture
    /// home in the demo, so snapshots don't show a temporary directory).
    pub fn display_path(&self, path: &str) -> String {
        if let Some(home) = &self.demo {
            if let Ok(rest) = std::path::Path::new(path).strip_prefix(home.path()) {
                return format!("~/{}", rest.display());
            }
        }
        agent_history_lib::short_path(path)
    }

    pub fn terminal(&self) -> agent_history_lib::Terminal {
        let preferred = self
            .settings
            .terminal()
            .as_deref()
            .and_then(agent_history_lib::Terminal::from_setting);
        agent_history_lib::Terminal::choose(preferred)
    }

    pub fn set_terminal(&mut self, terminal: agent_history_lib::Terminal) {
        if let Err(error) = self.settings.set_terminal(Some(terminal.setting())) {
            self.toast("Couldn't save settings", Some(error.to_string()), true);
        }
    }

    pub fn supports(&self, key: &SessionKey, operation: SessionOperation) -> bool {
        self.catalog
            .get(key)
            .is_some_and(|entry| self.history().supports(&entry.meta, operation))
    }

    pub fn exports_dir(&self) -> PathBuf {
        self.history().data_dir().join("exports")
    }

    pub fn run_action(&self, work: impl FnOnce(&AgentHistory) -> ActionOutcome + Send + 'static) {
        self.workers.run(work);
    }
}

pub fn star_keys(history: &AgentHistory) -> HashSet<SessionKey> {
    history
        .stars()
        .read()
        .into_iter()
        .map(|(harness, id)| SessionKey { harness, id })
        .collect()
}

pub fn group_key_of(entry: &Entry) -> String {
    entry
        .project
        .path()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "unknown".into())
}

/// The text a block shows, for find-in-transcript.
pub fn block_text(open: &OpenSession, block: &Block) -> String {
    let Some(transcript) = &open.transcript else {
        return String::new();
    };
    let Some(turn) = transcript.turns.get(block.turn) else {
        return String::new();
    };
    let part_text = |part: &Part| -> String {
        match part {
            Part::Text { text, .. } | Part::Thinking { text, .. } | Part::Notice { text, .. } => {
                text.clone()
            }
            Part::Answer {
                question, answer, ..
            } => format!("{question}\n{answer}"),
            Part::ToolCall(call) => format!("{} {}", call.name, call.target),
        }
    };
    match &block.kind {
        BlockKind::User => turn
            .parts
            .iter()
            .map(part_text)
            .collect::<Vec<_>>()
            .join("\n"),
        BlockKind::Steps(indices) => indices
            .iter()
            .filter_map(|i| turn.parts.get(*i))
            .map(part_text)
            .collect::<Vec<_>>()
            .join("\n"),
        BlockKind::Prose(i)
        | BlockKind::Thinking(i)
        | BlockKind::Notice(i)
        | BlockKind::Edit(i)
        | BlockKind::SubAgent(i) => turn.parts.get(*i).map(part_text).unwrap_or_default(),
    }
}

fn order_for(mode: SidebarMode, recent_order: RecentOrder) -> RecentOrder {
    match mode {
        SidebarMode::ByDate => recent_order,
        SidebarMode::ByProject => RecentOrder::Updated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pane_generations_follow_the_session_and_reject_late_results() {
        let mut app = crate::demo_app(false);
        app.toggle_split(false);
        let left = app.pane(false).unwrap().generation;
        let right = app.pane(true).unwrap().generation;
        assert_ne!(left, right);
        app.focus_other();
        assert!(app.apply(Message::TranscriptFailed {
            generation: right,
            error: "offline".into()
        }));
        assert_eq!(app.pane(true).unwrap().error.as_deref(), Some("offline"));
        assert!(app.pane(false).unwrap().error.is_none());
        assert!(app.apply(Message::Child {
            generation: right,
            call: "shared".into(),
            transcript: Err("missing".into())
        }));
        assert!(app.pane(true).unwrap().children.contains_key("shared"));
        assert!(app.pane(false).unwrap().children.is_empty());
        app.toggle_split(true);
        assert!(app.split.stacked);
        assert_eq!(app.pane(false).unwrap().generation, left);
        app.close_split();
        assert!(!app.apply(Message::Transcript {
            generation: right,
            transcript: Default::default(),
            change: TailChange::Reloaded
        }));
        assert_eq!(app.open.as_ref().unwrap().generation, left);
        app.toggle_split(true);
        assert_ne!(app.open.as_ref().unwrap().generation, right);
        app.set_scope(SessionScope::Archive);
        assert!(app.tabs.is_empty() && app.open.is_none() && app.split.other.is_none());
    }

    #[test]
    fn removing_the_focused_session_preserves_the_surviving_pane() {
        let mut app = crate::demo_app(false);
        app.keep_tab();
        app.toggle_split(false);
        let keep = app.pane(false).unwrap().key.clone();
        let generation = app.pane(false).unwrap().generation;
        let remove = app.selected.clone().unwrap();
        let entries = app
            .catalog
            .entries()
            .filter(|e| e.key() != remove)
            .cloned()
            .collect();
        app.apply(Message::Catalog {
            scope: app.scope,
            entries,
            stars: app.stars.clone(),
            labels: app.labels.clone(),
        });
        assert_eq!(app.selected, Some(keep));
        assert_eq!(app.open.as_ref().unwrap().generation, generation);
        assert!(app.split.other.is_none() && app.tabs.is_empty());
    }
}
