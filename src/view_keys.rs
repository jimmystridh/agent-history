use anyhow::Result;
use crossterm::event::{KeyCode, KeyModifiers};

use crate::app::{handle_picker_key, App, Mode};
use crate::html_export::export_html;
use crate::navigation::{refresh_view_after_tool_toggle, set_view_scroll};
use crate::session_actions::{
    archive_selected_session, repath_selected_session, unarchive_selected_session,
    undo_last_archive,
};
use crate::terminal_session::AppTerminal;
use crate::text_search::CaseInsensitiveQuery;
use crate::ui_layout::view_visible_height;

pub(crate) fn handle_view_key(
    app: &mut App,
    code: KeyCode,
    modifiers: KeyModifiers,
    terminal: &mut AppTerminal,
) -> Result<()> {
    if app.modals.picker_kind.is_some() {
        handle_picker_key(app, code);
        return Ok(());
    }

    if app.modals.show_help {
        match code {
            KeyCode::Esc | KeyCode::Char('?') => {
                app.modals.show_help = false;
            }
            _ => {}
        }
        return Ok(());
    }

    match code {
        KeyCode::Esc if app.modals.show_info => {
            app.modals.show_info = false;
            crossterm::execute!(terminal.backend_mut(), crossterm::event::EnableMouseCapture)?;
        }
        KeyCode::Char('?') if !app.is_input_active() => {
            if app.modals.show_info {
                crossterm::execute!(terminal.backend_mut(), crossterm::event::EnableMouseCapture)?;
            }
            app.open_help_modal();
        }
        KeyCode::Char('q') | KeyCode::Esc if !app.view.search_input && !app.modals.show_info => {
            app.mode = Mode::List;
        }
        KeyCode::Esc if app.view.search_input => {
            app.view.search_input = false;
        }
        KeyCode::Up => {
            if let Ok(size) = terminal.size() {
                let view_h = view_visible_height(size.height);
                let current = usize::from(app.view.scroll);
                set_view_scroll(app, current.saturating_sub(1), view_h);
            } else {
                app.view.scroll = app.view.scroll.saturating_sub(1);
            }
        }
        KeyCode::Down => {
            if let Ok(size) = terminal.size() {
                let view_h = view_visible_height(size.height);
                let current = usize::from(app.view.scroll);
                set_view_scroll(app, current.saturating_add(1), view_h);
            } else {
                app.view.scroll = app.view.scroll.saturating_add(1);
            }
        }
        KeyCode::PageUp => {
            if let Ok(size) = terminal.size() {
                let view_h = view_visible_height(size.height);
                let current = usize::from(app.view.scroll);
                set_view_scroll(app, current.saturating_sub(view_h), view_h);
            }
        }
        KeyCode::PageDown => {
            if let Ok(size) = terminal.size() {
                let view_h = view_visible_height(size.height);
                let current = usize::from(app.view.scroll);
                set_view_scroll(app, current.saturating_add(view_h), view_h);
            }
        }
        KeyCode::Home | KeyCode::Char('g') if !app.is_input_active() => {
            if let Ok(size) = terminal.size() {
                let view_h = view_visible_height(size.height);
                set_view_scroll(app, 0, view_h);
            } else {
                app.view.scroll = 0;
            }
        }
        KeyCode::End | KeyCode::Char('G') if !app.is_input_active() => {
            if let Ok(size) = terminal.size() {
                let view_h = view_visible_height(size.height);
                set_view_scroll(app, usize::MAX, view_h);
            }
        }
        KeyCode::Char('/') if !app.is_input_active() => {
            app.view.search_input = true;
            app.view.search_query.clear();
        }
        KeyCode::Char(c)
            if (c == 'T' || (c == 't' && modifiers.contains(KeyModifiers::SHIFT)))
                && !app.is_input_active() =>
        {
            app.view.expand_tools = !app.view.expand_tools;
            if app.view.show_tools {
                refresh_view_after_tool_toggle(app, terminal);
            }
        }
        KeyCode::Char('t')
            if !modifiers.contains(KeyModifiers::SHIFT) && !app.is_input_active() =>
        {
            app.view.show_tools = !app.view.show_tools;
            refresh_view_after_tool_toggle(app, terminal);
        }
        KeyCode::Enter if app.view.search_input => {
            app.view.search_matches.clear();
            app.view.search_index = 0;
            if !app.view.search_query.is_empty() {
                let query = CaseInsensitiveQuery::new(&app.view.search_query);
                for (i, line) in app.view.text.iter().enumerate() {
                    if query.matches(line) {
                        app.view.search_matches.push(i);
                    }
                }
                if let Some(&line_idx) = app.view.search_matches.first() {
                    if let Ok(size) = terminal.size() {
                        let view_h = view_visible_height(size.height);
                        set_view_scroll(app, line_idx, view_h);
                    } else {
                        app.view.scroll = line_idx.min(u16::MAX as usize) as u16;
                    }
                }
            }
            app.view.search_input = false;
        }
        KeyCode::Char('n') if !app.is_input_active() && !app.view.search_matches.is_empty() => {
            app.view.search_index = (app.view.search_index + 1) % app.view.search_matches.len();
            scroll_to_current_match(app, terminal);
        }
        KeyCode::Char('N') if !app.is_input_active() && !app.view.search_matches.is_empty() => {
            if app.view.search_index == 0 {
                app.view.search_index = app.view.search_matches.len() - 1;
            } else {
                app.view.search_index -= 1;
            }
            scroll_to_current_match(app, terminal);
        }
        KeyCode::Char(c) if app.view.search_input => {
            app.view.search_query.push(c);
        }
        KeyCode::Backspace if app.view.search_input => {
            app.view.search_query.pop();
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
        KeyCode::Char('e') if !app.is_input_active() => {
            if let Some(row) = app.selected_conversation() {
                if let Some(messages) = app.messages_cache.get(&row.id) {
                    if let Ok(path) = export_html(&row.id, &row.path, messages) {
                        let _ = open::that(path);
                    }
                }
            }
        }
        KeyCode::Char('a') if !app.is_input_active() => {
            let result = if app.viewing_archive {
                unarchive_selected_session(app)
            } else {
                archive_selected_session(app)
            };
            match result {
                Ok(()) => {
                    app.reset_view_state();
                }
                Err(error) => {
                    let action = if app.viewing_archive {
                        "restore"
                    } else {
                        "archive"
                    };
                    eprintln!("Failed to {} session: {}", action, error);
                }
            }
        }
        KeyCode::Char('A') if !app.is_input_active() => {
            app.reset_view_state();
            app.toggle_archive_view();
        }
        KeyCode::Char('u') if !app.is_input_active() => {
            if let Err(error) = undo_last_archive(app) {
                eprintln!("Failed to undo archive: {}", error);
            }
        }
        KeyCode::Char('i') if !app.is_input_active() => {
            app.modals.show_info = true;
            app.modals.show_help = false;
            crossterm::execute!(
                terminal.backend_mut(),
                crossterm::event::DisableMouseCapture
            )?;
        }
        KeyCode::Char('r') if !app.is_input_active() => {
            app.request_resume_selected();
        }
        KeyCode::Char('p') if !app.is_input_active() => {
            app.start_repath_selected();
        }
        _ => {}
    }

    Ok(())
}

fn scroll_to_current_match(app: &mut App, terminal: &AppTerminal) {
    let line_idx = app.view.search_matches[app.view.search_index];
    if let Ok(size) = terminal.size() {
        let view_h = view_visible_height(size.height);
        set_view_scroll(app, line_idx, view_h);
    } else {
        app.view.scroll = line_idx.min(u16::MAX as usize) as u16;
    }
}
