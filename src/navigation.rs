use agent_history_lib::Message;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::Terminal;
use std::io;
use std::path::PathBuf;

use crate::app::{App, Mode};
use crate::message_format::render_message_lines;
use crate::rows::RowItem;
use crate::text_search::CaseInsensitiveQuery;
use crate::ui_layout::{
    block_inner, list_layout, list_visible_height, rect_contains, view_layout, view_visible_height,
};

const MOUSE_SCROLL_LINES: usize = 3;

pub(crate) fn handle_list_mouse_event(app: &mut App, mouse: &MouseEvent, viewport: Rect) -> bool {
    let row_count = app.list.display_rows.len();
    if row_count == 0
        || app.modals.show_help
        || app.modals.show_info
        || app.modals.show_settings
        || app.is_input_active()
    {
        return false;
    }

    let chunks = list_layout(viewport);
    let table_area = chunks[2];
    let inner_area = block_inner(table_area).unwrap_or(table_area);
    let view_height = list_visible_height(viewport.height);
    let column = mouse.column;
    let row = mouse.row;
    let mut changed = false;

    match mouse.kind {
        MouseEventKind::Down(MouseButton::Left) => {
            if rect_contains(inner_area, column, row) {
                let offset = usize::from(row.saturating_sub(inner_area.y));
                let idx = app.list.top.saturating_add(offset);
                if idx < row_count {
                    if app.list.selected != idx {
                        app.list.selected = idx;
                        changed = true;
                    } else {
                        open_selected_session(app, Some(viewport.height));
                        changed = true;
                    }
                }
            }
        }
        MouseEventKind::ScrollUp => {
            if rect_contains(table_area, column, row) {
                let step = MOUSE_SCROLL_LINES.max(1);
                let prev_selected = app.list.selected;
                let prev_top = app.list.top;

                if app.list.selected > 0 {
                    app.list.selected = app.list.selected.saturating_sub(step);
                    if app.list.selected < app.list.top {
                        app.list.top = app.list.selected;
                    }
                } else if app.list.top > 0 {
                    app.list.top = app.list.top.saturating_sub(step);
                }

                if app.list.top > app.list.selected {
                    app.list.top = app.list.selected;
                }

                if prev_selected != app.list.selected || prev_top != app.list.top {
                    let (selected, top) =
                        clamp_list_window(app.list.selected, app.list.top, row_count, view_height);
                    app.list.selected = selected;
                    app.list.top = top;
                    changed = true;
                }
            }
        }
        MouseEventKind::ScrollDown => {
            if rect_contains(table_area, column, row) {
                let step = MOUSE_SCROLL_LINES.max(1);
                let prev_selected = app.list.selected;
                let prev_top = app.list.top;

                let last_index = row_count.saturating_sub(1);
                if app.list.selected < last_index {
                    app.list.selected = app.list.selected.saturating_add(step).min(last_index);
                    let visible_end = app.list.top.saturating_add(view_height.saturating_sub(1));
                    if app.list.selected > visible_end {
                        let new_top = app
                            .list
                            .selected
                            .saturating_sub(view_height.saturating_sub(1));
                        let max_top = row_count.saturating_sub(view_height);
                        app.list.top = new_top.min(max_top);
                    }
                } else {
                    let max_top = row_count.saturating_sub(view_height);
                    if app.list.top < max_top {
                        app.list.top = app.list.top.saturating_add(step).min(max_top);
                    }
                }

                if prev_selected != app.list.selected || prev_top != app.list.top {
                    let (selected, top) =
                        clamp_list_window(app.list.selected, app.list.top, row_count, view_height);
                    app.list.selected = selected;
                    app.list.top = top;
                    changed = true;
                }
            }
        }
        _ => {}
    }

    changed
}

pub(crate) fn handle_view_mouse_event(app: &mut App, mouse: &MouseEvent, viewport: Rect) -> bool {
    if app.modals.show_help || app.modals.show_settings || app.modals.show_info {
        return false;
    }

    let chunks = view_layout(viewport);
    let content_area = chunks[1];
    let view_height = view_visible_height(viewport.height);
    let current_scroll = usize::from(app.view.scroll);
    let column = mouse.column;
    let row = mouse.row;

    match mouse.kind {
        MouseEventKind::ScrollUp => {
            if rect_contains(content_area, column, row) {
                let step = MOUSE_SCROLL_LINES.max(1);
                let new_scroll = current_scroll.saturating_sub(step);
                if new_scroll != current_scroll {
                    set_view_scroll(app, new_scroll, view_height);
                    return true;
                }
            }
        }
        MouseEventKind::ScrollDown => {
            if rect_contains(content_area, column, row) {
                let step = MOUSE_SCROLL_LINES.max(1);
                let new_scroll = current_scroll.saturating_add(step);
                let before = app.view.scroll;
                set_view_scroll(app, new_scroll, view_height);
                if app.view.scroll != before {
                    return true;
                }
            }
        }
        _ => {}
    }

    false
}

pub(crate) fn open_selected_session(app: &mut App, viewport_height: Option<u16>) {
    let Some(row) = app.selected_conversation().cloned() else {
        return;
    };

    let messages = load_messages_for_row(app, &row).unwrap_or_default();
    app.view.show_tools = false;
    app.view.expand_tools = false;
    render_messages_into_view(app, &messages);
    app.view.scroll = 0;
    app.view.search_query.clear();
    app.view.search_matches.clear();
    app.view.search_index = 0;
    app.mode = Mode::View;

    if let Some(height) = viewport_height {
        let view_height = view_visible_height(height);
        set_view_scroll(app, usize::MAX, view_height);
    }
}

fn load_messages_for_row(app: &mut App, row: &RowItem) -> Option<Vec<Message>> {
    if let Some(cached) = app.messages_cache.get(&row.id) {
        return Some(cached.clone());
    }

    let file_path = PathBuf::from(&row.file_path);
    let messages = app
        .history
        .get_messages_for(row.harness, row.is_mission, &row.id, &file_path)
        .ok()?;
    app.messages_cache.insert(row.id.clone(), messages.clone());
    Some(messages)
}

fn render_messages_into_view(app: &mut App, messages: &[Message]) {
    let (lines, text) = render_message_lines(messages, app.view.show_tools, app.view.expand_tools);
    app.view.lines = lines;
    app.view.text = text;
}

pub(crate) fn adjust_list_window(app: &mut App, view_height: usize) {
    let (selected, top) = clamp_list_window(
        app.list.selected,
        app.list.top,
        app.list.display_rows.len(),
        view_height,
    );
    app.list.selected = selected;
    app.list.top = top;
}

fn clamp_list_window(
    selected: usize,
    top: usize,
    row_count: usize,
    view_height: usize,
) -> (usize, usize) {
    if row_count == 0 {
        return (0, 0);
    }

    let selected = selected.min(row_count - 1);
    let max_top = row_count.saturating_sub(view_height);
    let top = top.min(max_top).min(selected);
    let visible_height = view_height.max(1);
    if selected >= top.saturating_add(visible_height) {
        let desired_top = selected.saturating_sub(visible_height.saturating_sub(1));
        (selected, desired_top.min(max_top))
    } else {
        (selected, top)
    }
}

pub(crate) fn set_view_scroll(app: &mut App, value: usize, view_height: usize) {
    let max_scroll = app
        .view
        .lines
        .len()
        .saturating_sub(view_height)
        .min(u16::MAX as usize);
    let capped = value.min(max_scroll);
    app.view.scroll = capped as u16;
}

pub(crate) fn refresh_view_after_tool_toggle(
    app: &mut App,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
) {
    let Some(row) = app.selected_conversation().cloned() else {
        return;
    };
    let Some(messages) = load_messages_for_row(app, &row) else {
        return;
    };

    render_messages_into_view(app, &messages);
    refresh_search_matches(app);
    if let Ok(size) = terminal.size() {
        let view_height = view_visible_height(size.height);
        let current = usize::from(app.view.scroll);
        set_view_scroll(app, current, view_height);
    } else if app.view.lines.is_empty() {
        app.view.scroll = 0;
    }
}

fn refresh_search_matches(app: &mut App) {
    if app.view.search_query.is_empty() {
        return;
    }

    let query = CaseInsensitiveQuery::new(&app.view.search_query);
    let matches = matching_line_indices(&app.view.text, &query);
    if matches.is_empty() {
        app.view.search_matches.clear();
        app.view.search_index = 0;
    } else {
        app.view.search_matches = matches;
        app.view.search_index = app.view.search_index.min(app.view.search_matches.len() - 1);
    }
}

fn matching_line_indices(lines: &[String], query: &CaseInsensitiveQuery) -> Vec<usize> {
    lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| if query.matches(line) { Some(i) } else { None })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_list_window_resets_empty_lists() {
        assert_eq!(clamp_list_window(10, 5, 0, 8), (0, 0));
    }

    #[test]
    fn clamp_list_window_clamps_selection_to_display_rows() {
        assert_eq!(clamp_list_window(10, 0, 4, 8), (3, 0));
    }

    #[test]
    fn clamp_list_window_keeps_visible_selection_stable() {
        assert_eq!(clamp_list_window(6, 3, 20, 5), (6, 3));
    }

    #[test]
    fn clamp_list_window_scrolls_down_to_reveal_selection() {
        assert_eq!(clamp_list_window(12, 3, 20, 5), (12, 8));
    }

    #[test]
    fn clamp_list_window_limits_top_to_last_full_window() {
        assert_eq!(clamp_list_window(19, 30, 20, 5), (19, 15));
    }

    #[test]
    fn matching_line_indices_are_case_insensitive() {
        let lines = vec![
            "Alpha".to_string(),
            "beta".to_string(),
            "ALPHABET".to_string(),
        ];
        let query = CaseInsensitiveQuery::new("alpha");

        assert_eq!(matching_line_indices(&lines, &query), vec![0, 2]);
    }
}
