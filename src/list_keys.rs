use anyhow::Result;
use crossterm::event::{KeyCode, KeyModifiers};

use crate::app::{handle_picker_key, spawn_fs_watcher, spawn_list_search, spawn_sort, App};
use crate::config::{save_filter_pref, save_grouped_mode_pref, save_sort_prefs, save_watcher_pref};
use crate::html_export::export_html;
use crate::navigation::{adjust_list_window, open_selected_session};
use crate::session_actions::{
    archive_selected_session, duplicate_selected_session, rename_selected_session,
    repath_selected_session, unarchive_selected_session, undo_last_archive,
};
use crate::terminal_session::AppTerminal;
use crate::ui_layout::list_visible_height;

pub(crate) enum ListKeyOutcome {
    Continue,
    Quit,
}

pub(crate) fn handle_list_key(
    app: &mut App,
    code: KeyCode,
    modifiers: KeyModifiers,
    terminal: &mut AppTerminal,
) -> Result<ListKeyOutcome> {
    if app.modals.picker_kind.is_some() {
        handle_picker_key(app, code);
        return Ok(ListKeyOutcome::Continue);
    }

    if app.modals.show_help {
        match code {
            KeyCode::Esc | KeyCode::Char('?') => {
                app.modals.show_help = false;
            }
            _ => {}
        }
        return Ok(ListKeyOutcome::Continue);
    }

    match code {
        KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
            return Ok(ListKeyOutcome::Quit);
        }
        KeyCode::Char('q') if !app.list.search_input => return Ok(ListKeyOutcome::Quit),
        KeyCode::Esc if app.list.search_input => {
            app.list.search_input = false;
        }
        KeyCode::Esc if app.modals.show_info => {
            app.modals.show_info = false;
            crossterm::execute!(terminal.backend_mut(), crossterm::event::EnableMouseCapture)?;
        }
        KeyCode::Esc if app.modals.show_settings => {
            app.cancel_settings_modal();
        }
        KeyCode::Char('?') if !app.is_input_active() => {
            if app.modals.show_info {
                crossterm::execute!(terminal.backend_mut(), crossterm::event::EnableMouseCapture)?;
            }
            app.open_help_modal();
        }
        KeyCode::Char('s') if !app.is_input_active() => {
            app.open_sort_picker();
        }
        KeyCode::Char('H') if !app.is_input_active() => {
            app.open_harness_picker();
        }
        KeyCode::Char('o') if !app.is_input_active() => {
            app.list.sort_desc = !app.list.sort_desc;
            let _ = save_sort_prefs(app.list.sort_key, app.list.sort_desc);
            spawn_sort(app);
        }
        KeyCode::Char('w') if !app.is_input_active() => {
            if app.workers.watcher_enabled {
                app.workers.fs_ping_rx = None;
                app.workers.watcher_enabled = false;
            } else {
                spawn_fs_watcher(app);
                app.workers.watcher_enabled = app.workers.fs_ping_rx.is_some();
            }
            let _ = save_watcher_pref(app.workers.watcher_enabled);
        }
        KeyCode::Char('i') if !app.is_input_active() => {
            app.modals.show_info = true;
            app.modals.show_help = false;
            crossterm::execute!(
                terminal.backend_mut(),
                crossterm::event::DisableMouseCapture
            )?;
        }
        KeyCode::Char(',') if !app.is_input_active() => {
            app.open_settings_modal();
        }
        KeyCode::Char('r') if !app.is_input_active() => {
            app.request_resume_selected();
        }
        KeyCode::Char('a') if !app.is_input_active() => {
            if app.viewing_archive {
                if let Err(err) = unarchive_selected_session(app) {
                    eprintln!("Failed to restore session: {}", err);
                }
            } else if let Err(err) = archive_selected_session(app) {
                eprintln!("Failed to archive session: {}", err);
            }
        }
        KeyCode::Char('A') if !app.is_input_active() => {
            app.toggle_archive_view();
        }
        KeyCode::Char('d') if !app.is_input_active() => {
            if let Err(err) = duplicate_selected_session(app) {
                eprintln!("Failed to duplicate session: {}", err);
            }
        }
        KeyCode::Char('n') if !app.is_input_active() => {
            app.start_rename_selected();
        }
        KeyCode::Char('p') if !app.is_input_active() => {
            app.start_repath_selected();
        }
        KeyCode::Char('u') if !app.is_input_active() => {
            if let Err(err) = undo_last_archive(app) {
                eprintln!("Failed to undo archive: {}", err);
            }
        }
        KeyCode::Char('/') if !app.is_input_active() => {
            app.clear_list_search();
            app.list.search_input = true;
        }
        KeyCode::Enter if app.list.search_input => {
            spawn_list_search(app);
            app.list.search_input = false;
        }
        KeyCode::Backspace if app.list.search_input => {
            app.list.search_query.pop();
        }
        KeyCode::Char(c) if app.list.search_input => {
            app.list.search_query.push(c);
        }
        KeyCode::Esc if app.rename_input => {
            app.rename_input = false;
        }
        KeyCode::Enter if app.rename_input => {
            if let Err(error) = rename_selected_session(app) {
                eprintln!("Rename failed: {}", error);
            }
            app.rename_input = false;
        }
        KeyCode::Backspace if app.rename_input => {
            app.rename_query.pop();
        }
        KeyCode::Char(c) if app.rename_input => {
            app.rename_query.push(c);
        }
        KeyCode::Esc if app.repath_input => {
            app.repath_input = false;
        }
        KeyCode::Enter if app.repath_input => {
            if let Err(error) = repath_selected_session(app) {
                eprintln!("Repath failed: {}", error);
            }
            app.repath_input = false;
        }
        KeyCode::Backspace if app.repath_input => {
            app.repath_query.pop();
        }
        KeyCode::Char(c) if app.repath_input => {
            app.repath_query.push(c);
        }
        KeyCode::Enter if app.modals.show_settings => {
            app.save_settings_modal();
        }
        KeyCode::Up if app.modals.show_settings => {
            if app.modals.settings_selected_field > 0 {
                app.modals.settings_selected_field -= 1;
            }
        }
        KeyCode::Down if app.modals.show_settings => {
            if app.modals.settings_selected_field < 1 {
                app.modals.settings_selected_field += 1;
            }
        }
        KeyCode::Backspace
            if app.modals.show_settings && app.modals.settings_selected_field == 0 =>
        {
            app.modals.settings_claude_command.pop();
        }
        KeyCode::Char(c) if app.modals.show_settings && app.modals.settings_selected_field == 0 => {
            app.modals.settings_claude_command.push(c);
        }
        KeyCode::Char(' ') | KeyCode::Char('y') | KeyCode::Char('n')
            if app.modals.show_settings && app.modals.settings_selected_field == 1 =>
        {
            app.modals.settings_quit_after_launch = !app.modals.settings_quit_after_launch;
        }
        KeyCode::Up if !app.modals.show_settings => {
            if app.list.selected > 0 {
                app.list.selected -= 1;
                if app.list.selected < app.list.top {
                    app.list.top = app.list.selected;
                }
            }
        }
        KeyCode::Down if !app.modals.show_settings => {
            let row_count = app.list.display_rows.len();
            if app.list.selected + 1 < row_count {
                app.list.selected += 1;
                if let Ok(size) = terminal.size() {
                    let view_h = list_visible_height(size.height);
                    if app.list.selected >= app.list.top + view_h {
                        app.list.top = app.list.selected.saturating_sub(view_h.saturating_sub(1));
                    }
                }
            }
        }
        KeyCode::PageUp => {
            if let Ok(size) = terminal.size() {
                let view_h = list_visible_height(size.height);
                app.list.selected = app.list.selected.saturating_sub(view_h);
                adjust_list_window(app, view_h);
            }
        }
        KeyCode::PageDown => {
            if let Ok(size) = terminal.size() {
                let view_h = list_visible_height(size.height);
                let last_index = app.list.display_rows.len().saturating_sub(1);
                app.list.selected = (app.list.selected + view_h).min(last_index);
                adjust_list_window(app, view_h);
            }
        }
        KeyCode::Home | KeyCode::Char('g') if !app.is_input_active() => {
            app.list.selected = 0;
            app.list.top = 0;
        }
        KeyCode::End | KeyCode::Char('G') if !app.is_input_active() => {
            if !app.list.display_rows.is_empty() {
                app.list.selected = app.list.display_rows.len() - 1;
                if let Ok(size) = terminal.size() {
                    let view_h = list_visible_height(size.height);
                    adjust_list_window(app, view_h);
                }
            }
        }
        KeyCode::Enter => {
            if app.list.grouped_mode && app.is_group_selected() {
                app.toggle_group_at_selected();
            } else {
                let height = terminal.size().ok().map(|size| size.height);
                open_selected_session(app, height);
            }
        }
        KeyCode::Right if !app.is_input_active() => {
            if app.list.grouped_mode && app.is_group_selected() {
                app.expand_group_at_selected();
            }
        }
        KeyCode::Left if !app.is_input_active() => {
            if app.list.grouped_mode {
                app.collapse_group_at_selected();
            }
        }
        KeyCode::Char('f') if !app.is_input_active() => {
            if let Some(chosen) = app.selected_filter_path() {
                app.set_filter(Some(chosen.clone()));
                let _ = save_filter_pref(Some(&chosen));
            }
        }
        KeyCode::Char('x') if !app.is_input_active() => {
            app.set_filter(None);
            let _ = save_filter_pref(None);
        }
        KeyCode::Tab if !app.is_input_active() => {
            app.list.grouped_mode = !app.list.grouped_mode;
            let _ = save_grouped_mode_pref(app.list.grouped_mode);
            app.list.expanded_paths.clear();
            app.list.selected = 0;
            app.list.top = 0;
            app.rebuild_display_rows();
        }
        KeyCode::Char('e') if !app.is_input_active() => {
            if !app.is_group_selected() {
                if let Some(row) = app.selected_conversation() {
                    if let Some(messages) = app.messages_cache.get(&row.id) {
                        if let Ok(path) = export_html(&row.id, &row.path, messages) {
                            let _ = open::that(path);
                        }
                    }
                }
            }
        }
        _ => {}
    }

    Ok(ListKeyOutcome::Continue)
}
