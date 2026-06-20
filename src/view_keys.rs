use anyhow::Result;
use crossterm::event::{KeyCode, KeyModifiers};

use crate::app::{handle_picker_key, App, PickerAction};
use crate::app_state::Mode;
use crate::commands::{execute_shared_command, SharedCommand};
use crate::navigation::{refresh_view_after_tool_toggle, set_view_scroll};
use crate::session_actions::{repath_selected_session, transfer_selected_session};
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
        if let Some(PickerAction::Transfer(target)) = handle_picker_key(app, code) {
            if let Err(error) = transfer_selected_session(app, target) {
                app.set_status_message(format!("Transfer failed: {}", error));
            }
        }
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

    app.clear_status_message();

    match code {
        KeyCode::Esc if app.modals.show_info => {
            execute_shared_command(app, terminal, SharedCommand::CloseInfo)?;
        }
        KeyCode::Char('?') if !app.is_input_active() => {
            execute_shared_command(app, terminal, SharedCommand::OpenHelp)?;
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
            execute_shared_command(app, terminal, SharedCommand::ExportSelected)?;
        }
        KeyCode::Char('a') if !app.is_input_active() => {
            execute_shared_command(
                app,
                terminal,
                SharedCommand::ArchiveOrRestore {
                    return_to_list: true,
                },
            )?;
        }
        KeyCode::Char('A') if !app.is_input_active() => {
            execute_shared_command(
                app,
                terminal,
                SharedCommand::ToggleArchiveView {
                    return_to_list: true,
                },
            )?;
        }
        KeyCode::Char('u') if !app.is_input_active() => {
            execute_shared_command(app, terminal, SharedCommand::UndoLastArchive)?;
        }
        KeyCode::Char('i') if !app.is_input_active() => {
            execute_shared_command(app, terminal, SharedCommand::OpenInfo)?;
        }
        KeyCode::Char('r') if !app.is_input_active() => {
            execute_shared_command(app, terminal, SharedCommand::ResumeSelected)?;
        }
        KeyCode::Char('p') if !app.is_input_active() => {
            execute_shared_command(app, terminal, SharedCommand::StartRepath)?;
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
