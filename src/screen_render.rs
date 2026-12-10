use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table, Wrap};

use crate::app::App;
use crate::path_format::{format_path_cell, pad};
use crate::rows::{row_time_ms, time_column_label, DisplayRow, SortKey};
use crate::theme;
use crate::ui_format::{format_time, harness_color, highlight_current_line};
use crate::ui_layout::{list_layout, view_layout};

pub(crate) fn render_list(f: &mut ratatui::Frame, area: Rect, app: &App) {
    let chunks = list_layout(area);

    let width = chunks[2].width as usize;
    let badge_w = 3usize;
    let date_w = 16usize;
    let path_w = ((width as f32 * 0.35) as usize).clamp(20, 50);
    let msg_w = width.saturating_sub(badge_w + date_w + path_w + 9);

    let sorting_indicator = if app.workers.sorting_in_progress {
        " ⏳"
    } else {
        ""
    };
    let search_indicator = if app.workers.list_search_in_progress {
        " ⏳"
    } else {
        ""
    };
    let watch_indicator = if app.workers.watcher_enabled {
        " │ 👁 live"
    } else {
        ""
    };
    let grouped_indicator = if app.list.grouped_mode { " " } else { "" };
    let view_name = if app.is_viewing_archive() {
        "📦 Archive"
    } else {
        "🗂 Sessions"
    };
    let harness_label = match app.harness_filter() {
        Some(harness) if !app.is_viewing_archive() => format!(" │ 🤖 {}", harness.label()),
        _ => String::new(),
    };
    let mut title_text = if let Some(filter_path) = &app.list.filter_path {
        format!(
            " {} │ {} of {} │ {}{}{}{}{}{}│ 📁 {} ",
            view_name,
            app.list.rows.len(),
            app.list.all_rows.len(),
            sort_label(app),
            order_label(app),
            sorting_indicator,
            watch_indicator,
            harness_label,
            grouped_indicator,
            agent_history_lib::short_path(filter_path)
        )
    } else {
        format!(
            " {} │ {} of {} │ {}{}{}{}{}",
            view_name,
            app.list.rows.len(),
            app.list.all_rows.len(),
            sort_label(app),
            order_label(app),
            sorting_indicator,
            watch_indicator,
            harness_label
        )
    };
    if app.list.grouped_mode && app.list.filter_path.is_none() {
        title_text.push_str(" │ grouped ");
    }
    if !app.list.search_query.is_empty() || app.workers.list_search_in_progress {
        if app.workers.list_search_in_progress {
            title_text.push_str(&format!(
                " │ 🔍 '{}'{}",
                app.list.search_query, search_indicator
            ));
        } else {
            title_text.push_str(&format!(
                " │ 🔍 '{}' ({} found) │ x clear ",
                app.list.search_query,
                app.list.rows.len()
            ));
        }
    }
    let title = Paragraph::new(Line::from(Span::styled(
        title_text,
        Style::default().fg(theme::HEADER_FG).bg(theme::HEADER_BG),
    )));
    f.render_widget(title, chunks[0]);

    let header_text = format!(
        "{} │ {} │ {} │ {}",
        pad("", badge_w),
        pad(time_column_label(app.list.sort_key), date_w),
        pad("CWD", path_w),
        pad("First Message", msg_w)
    );
    let header_line = Line::from(Span::styled(
        header_text,
        Style::default()
            .fg(theme::TEXT_DIM)
            .bg(theme::HEADER_BG)
            .add_modifier(Modifier::BOLD),
    ));
    f.render_widget(Paragraph::new(header_line), chunks[1]);

    let rows: Vec<Row> = app
        .list
        .display_rows
        .iter()
        .enumerate()
        .skip(app.list.top)
        .take(chunks[2].height.max(1) as usize)
        .map(|(i, display_row)| match display_row {
            DisplayRow::Group {
                path,
                count,
                newest_id,
            } => {
                let expanded = app.list.expanded_paths.contains(path.as_str());
                let arrow = if expanded { "▼" } else { "▶" };
                let newest = app.row_by_id(newest_id.as_str());
                let date = newest
                    .map(|row| format_time(row_time_ms(row, app.list.sort_key)))
                    .unwrap_or_default();
                let newest_preview = newest.map(|row| row.first_msg.as_str()).unwrap_or("");
                let cwd_raw = agent_history_lib::short_path(path.as_str());
                let count_str = format!(" ({})", count);
                let path_content = format!("{} {}{}", arrow, cwd_raw, count_str);
                let cwd = format_path_cell(&path_content, path_w);
                let mut style = alternating_row_style(i);
                if i == app.list.selected {
                    style = selected_row_style();
                }
                let cells: Vec<Cell> = vec![
                    Cell::from(pad("", badge_w)),
                    separator_cell(),
                    Cell::from(pad(&date, date_w)),
                    separator_cell(),
                    Cell::from(Span::styled(
                        pad(&cwd, path_w),
                        Style::default()
                            .fg(theme::WARNING_BRIGHT)
                            .add_modifier(Modifier::BOLD),
                    )),
                    separator_cell(),
                    Cell::from(pad(newest_preview, msg_w)),
                ];
                Row::new(cells).style(style)
            }
            DisplayRow::Conversation { id } => {
                let Some(row) = app.row_by_id(id.as_str()) else {
                    return Row::new(Vec::<Cell>::new());
                };
                let date = format_time(row_time_ms(row, app.list.sort_key));
                let cwd_raw = agent_history_lib::short_path(&row.path);
                let cwd_display = if app.list.grouped_mode {
                    format!("  {}", cwd_raw)
                } else {
                    cwd_raw
                };
                let cwd = format_path_cell(&cwd_display, path_w);
                let mut style = alternating_row_style(i);
                if i == app.list.selected {
                    style = selected_row_style();
                }
                let cells: Vec<Cell> = vec![
                    Cell::from(Span::styled(
                        pad(row.harness.badge(), badge_w),
                        Style::default().fg(harness_color(row.harness)),
                    )),
                    separator_cell(),
                    Cell::from(pad(&date, date_w)),
                    separator_cell(),
                    Cell::from(Span::styled(
                        pad(&cwd, path_w),
                        Style::default().fg(theme::WARNING),
                    )),
                    separator_cell(),
                    Cell::from(title_line(app, row, msg_w)),
                ];
                Row::new(cells).style(style)
            }
        })
        .collect();

    let widths = [
        Constraint::Length(badge_w as u16),
        Constraint::Length(1),
        Constraint::Length(date_w as u16),
        Constraint::Length(1),
        Constraint::Length(path_w as u16),
        Constraint::Length(1),
        Constraint::Min(10),
    ];
    let table = Table::new(rows, widths).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme::PRIMARY_DIM)),
    );
    f.render_widget(table, chunks[2]);

    let archive_action = if app.is_viewing_archive() {
        "a restore"
    } else {
        "a archive"
    };
    let footer_text = if app.list.search_input {
        format!(" /{}  — Enter run  Esc cancel", app.list.search_query)
    } else if app.rename_input {
        format!(" Rename: {}_  — Enter save  Esc cancel", app.rename_query)
    } else if app.label_input {
        let current: Vec<String> = app
            .selected_conversation()
            .map(|row| app.row_labels(row).iter().map(|l| l.name.clone()).collect())
            .unwrap_or_default();
        let current = if current.is_empty() {
            "none".to_string()
        } else {
            current.join(", ")
        };
        format!(
            " Label: {}_  — Enter add or remove (comma-separate several)  Esc cancel  ·  now: {current}",
            app.label_query
        )
    } else if app.repath_input {
        format!(" Path: {}_  — Enter save  Esc cancel", app.repath_query)
    } else if let Some(status) = &app.status_message {
        format!(" {}  — ? help  q quit ", status)
    } else if app.list.grouped_mode {
        format!(" ↑↓ move  Enter expand/open  ←→ collapse/expand  Tab flat  / search  s sort  H harness  t transfer  e export  {}  A archive  ? help  q quit ", archive_action)
    } else {
        format!(" ↑↓ move  Enter open  Tab grouped  f filter  H harness  / search  s sort  t transfer  e export  n rename  {}  A archive  ? help  q quit ", archive_action)
    };
    let footer = Paragraph::new(Line::from(Span::styled(
        footer_text,
        Style::default().fg(theme::TEXT_DIM).bg(theme::HEADER_BG),
    )));
    f.render_widget(footer, chunks[3]);
}

pub(crate) fn render_view(f: &mut ratatui::Frame, area: Rect, app: &App) {
    let chunks = view_layout(area);

    let header = Paragraph::new(Line::from(Span::styled(
        " 💬 Conversation ",
        Style::default().fg(theme::HEADER_FG).bg(theme::HEADER_BG),
    )));
    f.render_widget(header, chunks[0]);

    let highlighted_lines =
        if !app.view.search_query.is_empty() && !app.view.search_matches.is_empty() {
            let current_match = app.view.search_matches[app.view.search_index];
            highlight_current_line(&app.view.lines, current_match)
        } else {
            app.view.lines.clone()
        };

    let paragraph = Paragraph::new(highlighted_lines)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(theme::PRIMARY_DIM)),
        )
        .wrap(Wrap { trim: false })
        .scroll((app.view.scroll, 0));
    f.render_widget(paragraph, chunks[1]);

    let archive_action = if app.is_viewing_archive() {
        "a restore"
    } else {
        "a archive"
    };
    let footer_text = if app.view.search_input {
        format!(" /{}", app.view.search_query)
    } else if app.repath_input {
        format!(" Path: {}_  — Enter save  Esc cancel", app.repath_query)
    } else if let Some(status) = &app.status_message {
        format!(" {}  — q back ", status)
    } else if !app.view.search_query.is_empty() {
        if app.view.search_matches.is_empty() {
            format!(" 0/0 — / search — t tools — T expand — {} ", archive_action)
        } else {
            format!(
                " {}/{} — n/N next/prev — / search — t tools — T expand — {} ",
                app.view.search_index + 1,
                app.view.search_matches.len(),
                archive_action
            )
        }
    } else {
        format!(
            " ↑↓ scroll  PgUp/Dn page  g/G top/bottom  / search  t tools  T expand  r resume  e export  {}  ? help  q back ",
            archive_action
        )
    };
    let footer = Paragraph::new(Line::from(Span::styled(
        footer_text,
        Style::default().fg(theme::TEXT_DIM).bg(theme::HEADER_BG),
    )));
    f.render_widget(footer, chunks[2]);
}

fn separator_cell() -> Cell<'static> {
    Cell::from(Span::styled(
        "│",
        Style::default().fg(theme::SURFACE_BORDER),
    ))
}

fn alternating_row_style(index: usize) -> Style {
    if index.is_multiple_of(2) {
        Style::default().fg(theme::TEXT_MUTED)
    } else {
        Style::default().fg(theme::TEXT_DIM)
    }
}

fn selected_row_style() -> Style {
    Style::default()
        .fg(theme::SELECTION_FG)
        .bg(theme::SELECTION_BG)
        .add_modifier(Modifier::BOLD)
}

fn order_label(app: &App) -> &'static str {
    if app.list.sort_desc {
        " desc"
    } else {
        " asc"
    }
}

fn sort_label(app: &App) -> &'static str {
    match app.list.sort_key {
        SortKey::Created => "created",
        SortKey::Path => "path",
        SortKey::LastMsg => "last",
    }
}

/// A row's title after its star, followed by its Labels as `#name`.
fn title_line<'a>(app: &App, row: &'a crate::rows::RowItem, width: usize) -> Line<'a> {
    let mut spans = Vec::new();
    let mut room = width;
    if app.is_starred(row) {
        spans.push(Span::styled("★ ", Style::default().fg(theme::WARNING)));
        room = room.saturating_sub(2);
    }
    let labels: Vec<Span> = app
        .row_labels(row)
        .iter()
        .map(|label| {
            Span::styled(
                format!(" #{}", label.name),
                Style::default().fg(theme::label_color(label.color)),
            )
        })
        .collect();
    let labels_width: usize = labels.iter().map(|span| span.content.chars().count()).sum();
    let title_room = room.saturating_sub(labels_width);
    let title: String = row.first_msg.chars().take(title_room).collect();
    let title_width = title.chars().count();
    spans.push(Span::raw(title));
    spans.extend(labels);
    let used = title_width + labels_width;
    if used < room {
        spans.push(Span::raw(" ".repeat(room - used)));
    }
    Line::from(spans)
}
