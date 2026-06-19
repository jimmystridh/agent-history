use agent_history_lib::{archive_root_dir, Harness, Message};
use anyhow::Result;
use crossterm::event::KeyCode;
use ratatui::text::Line;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::Instant;

use crate::background::{
    spawn_full_refresh_worker, spawn_list_search_worker, spawn_sort_worker, WorkerResult,
};
use crate::config::{
    load_claude_command_pref, load_filter_pref, load_grouped_mode_pref, load_harness_filter_pref,
    load_quit_after_launch_pref, load_sort_prefs, load_watcher_pref, save_claude_command_pref,
    save_harness_filter_pref, save_quit_after_launch_pref, save_sort_prefs,
};
use crate::first_message::{spawn_first_msg_loader, FirstMsgRequest, FirstMsgResult};
use crate::fs_watch::spawn_project_watcher;
use crate::rows::{
    build_display_rows, remove_row_by_id, rows_matching_filter, sort_rows_by, ArchivedAction,
    DisplayRow, RowItem, SortKey,
};
use crate::session_source::SessionSource;
use crate::text_search::CaseInsensitiveQuery;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    List,
    View,
}

pub(crate) struct App {
    projects_dir: PathBuf,
    base_projects_dir: PathBuf,
    viewing_archive: bool,
    harness_filter: Option<Harness>,
    messages_cache: HashMap<String, Vec<Message>>,
    last_archived: Option<ArchivedAction>,
    pub(crate) mode: Mode,
    pub(crate) list: ListState,
    pub(crate) view: ViewState,
    pub(crate) rename_input: bool,
    pub(crate) rename_query: String,
    pub(crate) repath_input: bool,
    pub(crate) repath_query: String,
    pub(crate) workers: WorkerState,
    pub(crate) modals: ModalState,
    pub(crate) resume_session_request: Option<(Harness, String, String)>,
    first_msg_tx: Option<Sender<FirstMsgRequest>>,
    first_msg_rx: Option<Receiver<FirstMsgResult>>,
    first_msg_pending: HashSet<String>,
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
    fn new(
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
    fn new() -> Self {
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

    fn reset(&mut self) {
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
    fn new(claude_command: String, quit_after_launch: bool) -> Self {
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
    fn new(watcher_enabled: bool, fs_ping_rx: Option<Receiver<Vec<PathBuf>>>) -> Self {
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

    fn next_sort_generation(&mut self) -> u64 {
        self.sort_generation = self.sort_generation.wrapping_add(1);
        self.sort_generation
    }

    fn next_list_search_generation(&mut self) -> u64 {
        self.list_search_generation = self.list_search_generation.wrapping_add(1);
        self.list_search_generation
    }

    fn next_update_generation(&mut self) -> u64 {
        self.update_generation = self.update_generation.wrapping_add(1);
        self.update_generation
    }
}

/// Which list the picker modal is currently presenting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickerKind {
    Sort,
    Harness,
}

impl App {
    pub(crate) fn new_with_projects(projects_dir: PathBuf) -> Result<Self> {
        let harness_filter_pref = load_harness_filter_pref();
        let initial_source = SessionSource::live(projects_dir.clone(), harness_filter_pref);
        let first_msg_source = SessionSource::live(projects_dir.clone(), harness_filter_pref);
        let (first_msg_tx, first_msg_rx) = spawn_first_msg_loader(first_msg_source);
        let mut first_msg_rx_opt = Some(first_msg_rx);
        let watch_pref = load_watcher_pref();
        let (sort_key_pref, sort_desc_pref) = load_sort_prefs();
        let filter_pref = load_filter_pref();
        let claude_command_pref = load_claude_command_pref();
        let quit_after_launch_pref = load_quit_after_launch_pref();

        let rows = initial_source.list_rows(SortKey::Created, true);

        let ping_rx = if watch_pref {
            spawn_project_watcher(&projects_dir)
        } else {
            None
        };

        let mut app = Self {
            projects_dir: projects_dir.clone(),
            base_projects_dir: projects_dir.clone(),
            viewing_archive: false,
            harness_filter: harness_filter_pref,
            messages_cache: HashMap::new(),
            last_archived: None,
            mode: Mode::List,
            list: ListState::new(
                rows.clone(),
                rows,
                sort_key_pref,
                sort_desc_pref,
                load_grouped_mode_pref(),
            ),
            view: ViewState::new(),
            rename_input: false,
            rename_query: String::new(),
            repath_input: false,
            repath_query: String::new(),
            workers: WorkerState::new(watch_pref, ping_rx),
            modals: ModalState::new(claude_command_pref.clone(), quit_after_launch_pref),
            resume_session_request: None,
            first_msg_tx: Some(first_msg_tx.clone()),
            first_msg_rx: first_msg_rx_opt.take(),
            first_msg_pending: HashSet::new(),
        };
        app.set_filter(filter_pref);
        Ok(app)
    }

    pub(crate) fn session_source(&self) -> SessionSource {
        if self.viewing_archive {
            SessionSource::archive(self.base_projects_dir.clone())
        } else {
            SessionSource::live(self.base_projects_dir.clone(), self.harness_filter)
        }
    }

    pub(crate) fn projects_dir(&self) -> &PathBuf {
        &self.projects_dir
    }

    pub(crate) fn base_projects_dir(&self) -> &PathBuf {
        &self.base_projects_dir
    }

    pub(crate) fn is_viewing_archive(&self) -> bool {
        self.viewing_archive
    }

    pub(crate) fn harness_filter(&self) -> Option<Harness> {
        self.harness_filter
    }

    pub(crate) fn cached_message_count(&self, id: &str) -> Option<usize> {
        self.messages_cache.get(id).map(Vec::len)
    }

    pub(crate) fn load_messages_for_row(&mut self, row: &RowItem) -> Option<Vec<Message>> {
        if let Some(cached) = self.messages_cache.get(&row.id) {
            return Some(cached.clone());
        }

        let file_path = PathBuf::from(&row.file_path);
        let messages = self
            .session_source()
            .get_messages_for(row.harness, row.is_mission, &row.id, &file_path)
            .ok()?;
        self.cache_messages(row.id.clone(), messages.clone());
        Some(messages)
    }

    pub(crate) fn cache_messages(&mut self, id: String, messages: Vec<Message>) {
        if !messages.is_empty() {
            self.messages_cache.insert(id, messages);
        }
    }

    pub(crate) fn remove_session_cache(&mut self, id: &str) {
        self.messages_cache.remove(id);
        self.first_msg_pending.remove(id);
    }

    pub(crate) fn queue_first_msg_request(&mut self, row: RowItem) {
        if !row.first_msg.is_empty()
            || self.apply_cached_first_message(&row.id)
            || self.first_msg_pending.contains(&row.id)
        {
            return;
        }

        let Some(tx) = self.first_msg_tx.as_ref() else {
            return;
        };

        let request = FirstMsgRequest {
            id: row.id.clone(),
            file_path: row.file_path,
            harness: row.harness,
            is_mission: row.is_mission,
        };
        if tx.send(request).is_ok() {
            self.first_msg_pending.insert(row.id);
        } else {
            self.first_msg_tx = None;
        }
    }

    pub(crate) fn drain_first_message_results(&mut self) -> Vec<FirstMsgResult> {
        let mut results = Vec::new();
        let mut channel_disconnected = false;

        if let Some(rx) = &self.first_msg_rx {
            loop {
                match rx.try_recv() {
                    Ok(result) => results.push(result),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        channel_disconnected = true;
                        break;
                    }
                }
            }
        }

        if channel_disconnected {
            self.first_msg_rx = None;
        }

        results
    }

    pub(crate) fn apply_first_message_result(&mut self, result: FirstMsgResult) {
        let FirstMsgResult {
            id,
            first_msg,
            messages,
        } = result;
        self.first_msg_pending.remove(&id);
        self.cache_messages(id.clone(), messages);
        if let Some(first) = first_msg {
            self.set_row_first_msg(&id, &first);
        }
    }

    pub(crate) fn set_row_first_msg(&mut self, id: &str, first_msg: &str) {
        let first_msg = first_msg.to_string();
        self.update_row(id, |row| {
            row.first_msg = first_msg.clone();
        });
    }

    pub(crate) fn set_row_path(&mut self, id: &str, path: &str, file_path: &str) {
        let path = path.to_string();
        let file_path = file_path.to_string();
        self.update_row(id, |row| {
            row.path = path.clone();
            row.file_path = file_path.clone();
        });
    }

    pub(crate) fn remove_session_from_rows(&mut self, id: &str) {
        self.remove_session_cache(id);
        let _ = remove_row_by_id(&mut self.list.all_rows, id);
        let _ = remove_row_by_id(&mut self.list.rows, id);
        self.rebuild_display_rows();
        self.adjust_selection_after_change();
    }

    pub(crate) fn insert_session_row(&mut self, row: RowItem) -> bool {
        self.remove_session_cache(&row.id);
        self.list.all_rows.push(row.clone());
        sort_rows_by(
            &mut self.list.all_rows,
            self.list.sort_key,
            self.list.sort_desc,
        );

        let include_row = self
            .list
            .filter_path
            .as_ref()
            .is_none_or(|path| row.path == *path);
        if self.list.search_query.is_empty() && include_row {
            self.list.rows.push(row);
            sort_rows_by(&mut self.list.rows, self.list.sort_key, self.list.sort_desc);
            self.rebuild_display_rows();
            true
        } else {
            false
        }
    }

    pub(crate) fn retain_first_message_pending_for_loaded_rows(&mut self) {
        self.first_msg_pending
            .retain(|id| self.list.all_rows.iter().any(|row| &row.id == id));
    }

    pub(crate) fn apply_sorted_rows(&mut self, rows: Vec<RowItem>) {
        self.list.rows = rows;
        self.rebuild_display_rows();
    }

    pub(crate) fn apply_list_search_rows(&mut self, rows: Vec<RowItem>) {
        self.list.rows = rows;
        self.list.selected = 0;
        self.list.top = 0;
        self.rebuild_display_rows();
    }

    pub(crate) fn apply_full_refresh_rows(&mut self, rows: Vec<RowItem>) -> bool {
        let mut new_rows: Vec<RowItem> = rows
            .into_iter()
            .filter(|row| Path::new(&row.file_path).exists())
            .collect();
        self.preserve_loaded_first_messages(&mut new_rows);

        self.list.all_rows = new_rows;
        self.retain_first_message_pending_for_loaded_rows();

        if self.list.search_query.is_empty() {
            self.sync_rows_from_all();
            self.restore_list_position();
            false
        } else {
            self.clear_pending_list_position();
            self.list.selected = 0;
            self.list.top = 0;
            true
        }
    }

    pub(crate) fn set_last_archived(&mut self, action: ArchivedAction) {
        self.last_archived = Some(action);
    }

    pub(crate) fn last_archived(&self) -> Option<ArchivedAction> {
        self.last_archived.clone()
    }

    pub(crate) fn clear_last_archived(&mut self) {
        self.last_archived = None;
    }

    pub(crate) fn adjust_selection_after_change(&mut self) {
        let row_count = self.list.display_rows.len();
        if row_count == 0 {
            self.list.selected = 0;
            self.list.top = 0;
            return;
        }

        if self.list.selected >= row_count {
            self.list.selected = row_count - 1;
        }

        if self.list.top > self.list.selected {
            self.list.top = self.list.selected;
        }

        let max_top = row_count.saturating_sub(1);
        if self.list.top > max_top {
            self.list.top = max_top;
        }
    }

    fn apply_cached_first_message(&mut self, id: &str) -> bool {
        let Some(messages) = self.messages_cache.get(id) else {
            return false;
        };
        let Some(first_text) = crate::message_format::first_nonempty_text(messages) else {
            return false;
        };

        self.set_row_first_msg(id, &first_text);
        self.first_msg_pending.remove(id);
        true
    }

    fn update_row(&mut self, id: &str, mut update: impl FnMut(&mut RowItem)) {
        if let Some(row) = self.list.all_rows.iter_mut().find(|row| row.id == id) {
            update(row);
        }
        if let Some(row) = self.list.rows.iter_mut().find(|row| row.id == id) {
            update(row);
        }
    }

    fn preserve_loaded_first_messages(&self, new_rows: &mut [RowItem]) {
        for new_row in new_rows {
            if new_row.first_msg.is_empty() {
                if let Some(old_row) = self.list.all_rows.iter().find(|row| row.id == new_row.id) {
                    if !old_row.first_msg.is_empty() {
                        new_row.first_msg = old_row.first_msg.clone();
                    }
                }
            }
        }
    }

    pub(crate) fn set_filter(&mut self, path: Option<String>) {
        self.list.filter_path = path;
        self.clear_list_search();
        self.clear_pending_list_position();
        self.list.selected = 0;
        self.list.top = 0;
        self.sync_rows_from_all();
        self.rebuild_display_rows();
    }

    pub(crate) fn clear_list_search(&mut self) {
        self.list.search_input = false;
        self.list.search_query.clear();
        self.workers.list_search_rx = None;
        self.workers.list_search_in_progress = false;
        self.workers.next_list_search_generation();
    }

    pub(crate) fn sync_rows_from_all(&mut self) {
        self.list.rows =
            rows_matching_filter(&self.list.all_rows, self.list.filter_path.as_deref());
        apply_sort(self);
    }

    pub(crate) fn is_input_active(&self) -> bool {
        self.list.search_input
            || self.view.search_input
            || self.modals.show_settings
            || self.rename_input
            || self.repath_input
            || self.modals.picker_kind.is_some()
    }

    pub(crate) fn clear_pending_list_position(&mut self) {
        self.list.pending_selected_id = None;
        self.list.pending_selected_index = None;
        self.list.pending_selected_offset = None;
    }

    pub(crate) fn snapshot_list_position(&mut self) {
        let id = match self.list.display_rows.get(self.list.selected) {
            Some(DisplayRow::Conversation { id }) => Some(id.clone()),
            Some(DisplayRow::Group { path, .. }) => self
                .list
                .rows
                .iter()
                .find(|r| &r.path == path)
                .map(|r| r.id.clone()),
            None => None,
        };
        if let Some(id) = id {
            self.list.pending_selected_id = Some(id);
            self.list.pending_selected_index = Some(self.list.selected);
            self.list.pending_selected_offset =
                Some(self.list.selected.saturating_sub(self.list.top));
        } else {
            self.clear_pending_list_position();
        }
    }

    pub(crate) fn restore_list_position(&mut self) {
        self.rebuild_display_rows();

        let saved_id = self.list.pending_selected_id.take();
        let saved_index = self.list.pending_selected_index.take();
        let offset = self.list.pending_selected_offset.take().unwrap_or(0);

        if self.list.display_rows.is_empty() {
            self.list.selected = 0;
            self.list.top = 0;
            return;
        }

        let mut target_index = saved_index.unwrap_or_else(|| {
            self.list
                .selected
                .min(self.list.display_rows.len().saturating_sub(1))
        });

        if let Some(id) = saved_id {
            if let Some(pos) = self.list.display_rows.iter().position(
                |dr| matches!(dr, DisplayRow::Conversation { id: row_id } if row_id == &id),
            ) {
                target_index = pos;
            }
        }

        target_index = target_index.min(self.list.display_rows.len().saturating_sub(1));
        self.list.selected = target_index;

        let kept_offset = offset.min(self.list.selected);
        self.list.top = self.list.selected.saturating_sub(kept_offset);
    }

    pub(crate) fn rebuild_display_rows(&mut self) {
        self.list.display_rows = build_display_rows(
            &self.list.rows,
            self.list.grouped_mode,
            &self.list.expanded_paths,
            self.list.sort_key,
        );
    }

    pub(crate) fn toggle_group_at_selected(&mut self) {
        if let Some(DisplayRow::Group { path, .. }) = self.list.display_rows.get(self.list.selected)
        {
            let path = path.clone();
            if self.list.expanded_paths.contains(&path) {
                self.list.expanded_paths.remove(&path);
            } else {
                self.list.expanded_paths.insert(path);
            }
            self.rebuild_display_rows();
        }
    }

    pub(crate) fn expand_group_at_selected(&mut self) {
        if let Some(DisplayRow::Group { path, .. }) = self.list.display_rows.get(self.list.selected)
        {
            if !self.list.expanded_paths.contains(path) {
                let path = path.clone();
                self.list.expanded_paths.insert(path);
                self.rebuild_display_rows();
            }
        }
    }

    pub(crate) fn collapse_group_at_selected(&mut self) {
        match self.list.display_rows.get(self.list.selected) {
            Some(DisplayRow::Group { path, .. }) => {
                if self.list.expanded_paths.contains(path) {
                    let path = path.clone();
                    self.list.expanded_paths.remove(&path);
                    self.rebuild_display_rows();
                }
            }
            Some(DisplayRow::Conversation { id }) => {
                let Some(path) = self.row_by_id(id).map(|row| row.path.clone()) else {
                    return;
                };
                if self.list.expanded_paths.contains(&path) {
                    self.list.expanded_paths.remove(&path);
                    self.rebuild_display_rows();
                    for (i, dr) in self.list.display_rows.iter().enumerate() {
                        if let DisplayRow::Group { path: gp, .. } = dr {
                            if *gp == path {
                                self.list.selected = i;
                                break;
                            }
                        }
                    }
                }
            }
            None => {}
        }
    }

    pub(crate) fn is_group_selected(&self) -> bool {
        matches!(
            self.list.display_rows.get(self.list.selected),
            Some(DisplayRow::Group { .. })
        )
    }

    pub(crate) fn selected_conversation(&self) -> Option<&RowItem> {
        match self.list.display_rows.get(self.list.selected) {
            Some(DisplayRow::Conversation { id }) => self.row_by_id(id),
            _ => None,
        }
    }

    pub(crate) fn row_by_id(&self, id: &str) -> Option<&RowItem> {
        self.list.rows.iter().find(|row| row.id == id)
    }

    pub(crate) fn selected_filter_path(&self) -> Option<String> {
        match self.list.display_rows.get(self.list.selected) {
            Some(DisplayRow::Group { path, .. }) => Some(path.clone()),
            Some(DisplayRow::Conversation { id }) => self
                .row_by_id(id)
                .and_then(|row| (!row.path.is_empty()).then(|| row.path.clone())),
            _ => None,
        }
    }

    pub(crate) fn reset_view_state(&mut self) {
        self.mode = Mode::List;
        self.view.reset();
    }

    pub(crate) fn open_help_modal(&mut self) {
        self.modals.show_help = true;
        self.modals.show_info = false;
        self.modals.show_settings = false;
    }

    pub(crate) fn open_info_modal(&mut self) {
        self.modals.show_info = true;
        self.modals.show_help = false;
    }

    pub(crate) fn close_info_modal(&mut self) {
        self.modals.show_info = false;
    }

    pub(crate) fn open_settings_modal(&mut self) {
        self.modals.show_help = false;
        self.modals.show_settings = true;
        self.modals.settings_selected_field = 0;
        self.modals.settings_claude_command = load_claude_command_pref();
        self.modals.settings_quit_after_launch = load_quit_after_launch_pref();
    }

    pub(crate) fn cancel_settings_modal(&mut self) {
        self.modals.show_settings = false;
        self.modals.settings_selected_field = 0;
        self.modals.settings_claude_command = load_claude_command_pref();
        self.modals.settings_quit_after_launch = load_quit_after_launch_pref();
    }

    pub(crate) fn save_settings_modal(&mut self) {
        let _ = save_claude_command_pref(&self.modals.settings_claude_command);
        let _ = save_quit_after_launch_pref(self.modals.settings_quit_after_launch);
        self.modals.show_settings = false;
        self.modals.settings_selected_field = 0;
    }

    pub(crate) fn request_resume_selected(&mut self) {
        if let Some(row) = self.selected_conversation() {
            self.resume_session_request = Some((row.harness, row.id.clone(), row.path.clone()));
        }
    }

    pub(crate) fn start_rename_selected(&mut self) {
        if let Some(first_msg) = self
            .selected_conversation()
            .map(|row| row.first_msg.clone())
        {
            self.rename_input = true;
            self.rename_query = first_msg;
        }
    }

    pub(crate) fn start_repath_selected(&mut self) {
        if let Some(path) = self.selected_conversation().map(|row| row.path.clone()) {
            self.repath_input = true;
            self.repath_query = path;
        }
    }

    pub(crate) fn toggle_archive_view(&mut self) {
        self.viewing_archive = !self.viewing_archive;
        let archive_dir = archive_root_dir(&self.base_projects_dir);
        let claude_dir = if self.viewing_archive {
            archive_dir.clone()
        } else {
            self.base_projects_dir.clone()
        };
        self.projects_dir = claude_dir.clone();

        self.list.all_rows.clear();
        self.list.rows.clear();
        self.messages_cache.clear();
        self.first_msg_pending.clear();
        self.list.filter_path = None;
        self.clear_list_search();
        self.list.expanded_paths.clear();
        self.list.selected = 0;
        self.list.top = 0;
        self.last_archived = None;

        let (first_msg_tx, first_msg_rx) = spawn_first_msg_loader(self.session_source());
        self.first_msg_tx = Some(first_msg_tx);
        self.first_msg_rx = Some(first_msg_rx);

        if self.workers.watcher_enabled {
            self.workers.fs_ping_rx = spawn_project_watcher(&claude_dir);
        }

        let rows = self
            .session_source()
            .list_rows(self.list.sort_key, self.list.sort_desc);
        self.list.all_rows = rows.clone();
        self.list.rows = rows;

        self.rebuild_display_rows();
    }

    pub(crate) fn open_sort_picker(&mut self) {
        self.modals.picker_kind = Some(PickerKind::Sort);
        self.modals.picker_selected = match self.list.sort_key {
            SortKey::Created => 0,
            SortKey::Path => 1,
            SortKey::LastMsg => 2,
        };
    }

    pub(crate) fn open_harness_picker(&mut self) {
        if self.viewing_archive {
            return;
        }
        self.modals.picker_kind = Some(PickerKind::Harness);
        self.modals.picker_selected = match self.harness_filter {
            None => 0,
            Some(Harness::Claude) => 1,
            Some(Harness::Codex) => 2,
            Some(Harness::Droid) => 3,
            Some(Harness::Opencode) => 4,
        };
    }

    pub(crate) fn confirm_picker(&mut self) {
        match self.modals.picker_kind {
            Some(PickerKind::Sort) => {
                let new_key = match self.modals.picker_selected {
                    0 => SortKey::Created,
                    1 => SortKey::Path,
                    _ => SortKey::LastMsg,
                };
                if new_key != self.list.sort_key {
                    self.list.sort_key = new_key;
                    let _ = save_sort_prefs(self.list.sort_key, self.list.sort_desc);
                    spawn_sort(self);
                }
            }
            Some(PickerKind::Harness) => {
                let new_filter = match self.modals.picker_selected {
                    0 => None,
                    1 => Some(Harness::Claude),
                    2 => Some(Harness::Codex),
                    3 => Some(Harness::Droid),
                    _ => Some(Harness::Opencode),
                };
                if new_filter != self.harness_filter {
                    self.harness_filter = new_filter;
                    let _ = save_harness_filter_pref(self.harness_filter);
                    self.reload_unified();
                }
            }
            None => {}
        }
        self.modals.picker_kind = None;
    }

    pub(crate) fn close_picker(&mut self) {
        self.modals.picker_kind = None;
    }

    fn picker_item_count(&self) -> usize {
        match self.modals.picker_kind {
            Some(PickerKind::Sort) => 3,
            Some(PickerKind::Harness) => 5,
            None => 0,
        }
    }

    pub(crate) fn move_picker(&mut self, delta: i32) {
        if self.modals.picker_kind.is_none() {
            return;
        }
        let count = self.picker_item_count();
        if count == 0 {
            return;
        }
        let i = self.modals.picker_selected as i32 + delta;
        self.modals.picker_selected = i.rem_euclid(count as i32) as usize;
    }

    pub(crate) fn reload_unified(&mut self) {
        let rows = self
            .session_source()
            .list_rows(self.list.sort_key, self.list.sort_desc);
        self.list.all_rows = rows;
        if self.list.search_query.is_empty() {
            self.sync_rows_from_all();
            self.list.selected = 0;
            self.list.top = 0;
            self.rebuild_display_rows();
        } else {
            spawn_list_search(self);
        }
    }
}

pub(crate) fn handle_picker_key(app: &mut App, code: KeyCode) {
    match code {
        KeyCode::Esc => app.close_picker(),
        KeyCode::Enter => app.confirm_picker(),
        KeyCode::Up => app.move_picker(-1),
        KeyCode::Down => app.move_picker(1),
        KeyCode::Char('k') => app.move_picker(-1),
        KeyCode::Char('j') => app.move_picker(1),
        _ => {}
    }
}

pub(crate) fn spawn_sort(app: &mut App) {
    let generation = app.workers.next_sort_generation();
    app.workers.sort_rx = Some(spawn_sort_worker(
        generation,
        app.list.rows.clone(),
        app.list.sort_key,
        app.list.sort_desc,
    ));
    app.workers.sorting_in_progress = true;
}

pub(crate) fn spawn_list_search(app: &mut App) {
    let generation = app.workers.next_list_search_generation();
    app.workers.list_search_rx = Some(spawn_list_search_worker(
        generation,
        app.session_source(),
        CaseInsensitiveQuery::new(&app.list.search_query),
        app.list.all_rows.clone(),
        app.list.sort_key,
        app.list.sort_desc,
    ));
    app.workers.list_search_in_progress = true;
}

pub(crate) fn spawn_full_refresh(app: &mut App) {
    app.snapshot_list_position();
    let generation = app.workers.next_update_generation();
    app.workers.update_rx = Some(spawn_full_refresh_worker(
        generation,
        app.session_source(),
        app.list.sort_key,
        app.list.sort_desc,
    ));
    app.workers.updating_in_progress = true;
}

pub(crate) fn apply_sort(app: &mut App) {
    sort_rows_by(&mut app.list.rows, app.list.sort_key, app.list.sort_desc);
}

pub(crate) fn spawn_fs_watcher(app: &mut App) {
    app.workers.fs_ping_rx = spawn_project_watcher(&app.projects_dir);
}
