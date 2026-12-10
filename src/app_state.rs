use ratatui::text::Line;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use crate::background::WorkerResult;
use crate::rows::{DisplayRow, RowItem, SortKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    List,
    View,
}

pub(crate) struct ListState {
    pub(crate) all_rows: Vec<RowItem>,
    pub(crate) rows: Vec<RowItem>,
    pub(crate) selected: usize,
    pub(crate) top: usize,
    pub(crate) filter_path: Option<String>,
    pub(crate) sort_key: SortKey,
    pub(crate) sort_desc: bool,
    pub(crate) search_input: bool,
    pub(crate) search_query: String,
    pub(crate) pending_selected_id: Option<String>,
    pub(crate) pending_selected_index: Option<usize>,
    pub(crate) pending_selected_offset: Option<usize>,
    pub(crate) grouped_mode: bool,
    pub(crate) expanded_paths: HashSet<String>,
    pub(crate) display_rows: Vec<DisplayRow>,
}

impl ListState {
    pub(crate) fn new(
        all_rows: Vec<RowItem>,
        rows: Vec<RowItem>,
        sort_key: SortKey,
        sort_desc: bool,
        grouped_mode: bool,
    ) -> Self {
        Self {
            all_rows,
            rows,
            selected: 0,
            top: 0,
            filter_path: None,
            sort_key,
            sort_desc,
            search_input: false,
            search_query: String::new(),
            pending_selected_id: None,
            pending_selected_index: None,
            pending_selected_offset: None,
            grouped_mode,
            expanded_paths: HashSet::new(),
            display_rows: Vec::new(),
        }
    }
}

pub(crate) struct ViewState {
    pub(crate) lines: Vec<Line<'static>>,
    pub(crate) scroll: u16,
    pub(crate) text: Vec<String>,
    pub(crate) show_tools: bool,
    pub(crate) expand_tools: bool,
    pub(crate) search_input: bool,
    pub(crate) search_query: String,
    pub(crate) search_matches: Vec<usize>,
    pub(crate) search_index: usize,
}

impl ViewState {
    pub(crate) fn new() -> Self {
        Self {
            lines: Vec::new(),
            scroll: 0,
            text: Vec::new(),
            show_tools: false,
            expand_tools: false,
            search_input: false,
            search_query: String::new(),
            search_matches: Vec::new(),
            search_index: 0,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.lines.clear();
        self.text.clear();
        self.scroll = 0;
        self.show_tools = false;
        self.expand_tools = false;
        self.search_input = false;
        self.search_query.clear();
        self.search_matches.clear();
        self.search_index = 0;
    }
}

pub(crate) struct ModalState {
    pub(crate) show_info: bool,
    pub(crate) show_help: bool,
    pub(crate) show_settings: bool,
    pub(crate) settings_claude_command: String,
    pub(crate) settings_quit_after_launch: bool,
    pub(crate) settings_selected_field: usize,
    pub(crate) picker_kind: Option<PickerKind>,
    pub(crate) picker_selected: usize,
}

impl ModalState {
    pub(crate) fn new(claude_command: String, quit_after_launch: bool) -> Self {
        Self {
            show_info: false,
            show_help: false,
            show_settings: false,
            settings_claude_command: claude_command,
            settings_quit_after_launch: quit_after_launch,
            settings_selected_field: 0,
            picker_kind: None,
            picker_selected: 0,
        }
    }
}

/// Semantic search (ADR 0006) as the settings modal shows it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SemanticView {
    Unavailable,
    Off,
    Downloading { done: u64, total: u64 },
    Embedding { done: usize, total: usize },
    Ready { sessions: usize },
    Failed(String),
}

pub(crate) struct SemanticState {
    pub(crate) worker: Option<agent_history_lib::semantic::SemanticWorker>,
    pub(crate) events: Option<Receiver<agent_history_lib::semantic::SemanticEvent>>,
    pub(crate) view: SemanticView,
    /// Space was pressed once on an on index: the next press deletes it.
    pub(crate) confirm_off: bool,
}

pub(crate) struct WorkerState {
    pub(crate) sorting_in_progress: bool,
    pub(crate) sort_generation: u64,
    pub(crate) sort_rx: Option<Receiver<WorkerResult<Vec<RowItem>>>>,
    pub(crate) list_search_in_progress: bool,
    pub(crate) list_search_generation: u64,
    pub(crate) list_search_rx: Option<Receiver<WorkerResult<Vec<RowItem>>>>,
    pub(crate) updating_in_progress: bool,
    pub(crate) update_generation: u64,
    pub(crate) update_rx: Option<Receiver<WorkerResult<Vec<RowItem>>>>,
    pub(crate) fs_ping_rx: Option<Receiver<Vec<PathBuf>>>,
    pub(crate) watcher_enabled: bool,
    pub(crate) last_renamed: Option<(PathBuf, Instant)>,
    pub(crate) fs_debounce_until: Option<Instant>,
}

impl WorkerState {
    pub(crate) fn new(watcher_enabled: bool, fs_ping_rx: Option<Receiver<Vec<PathBuf>>>) -> Self {
        Self {
            sorting_in_progress: false,
            sort_generation: 0,
            sort_rx: None,
            list_search_in_progress: false,
            list_search_generation: 0,
            list_search_rx: None,
            updating_in_progress: false,
            update_generation: 0,
            update_rx: None,
            fs_ping_rx,
            watcher_enabled,
            last_renamed: None,
            fs_debounce_until: None,
        }
    }

    pub(crate) fn next_sort_generation(&mut self) -> u64 {
        self.sort_generation = self.sort_generation.wrapping_add(1);
        self.sort_generation
    }

    pub(crate) fn next_list_search_generation(&mut self) -> u64 {
        self.list_search_generation = self.list_search_generation.wrapping_add(1);
        self.list_search_generation
    }

    pub(crate) fn next_update_generation(&mut self) -> u64 {
        self.update_generation = self.update_generation.wrapping_add(1);
        self.update_generation
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickerKind {
    Sort,
    Harness,
    Transfer,
}
