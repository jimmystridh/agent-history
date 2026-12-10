use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

use crate::app::App;
use crate::app_state::{Mode, PickerKind};
use crate::rows::{RowItem, SortKey};
use crate::theme;
use crate::ui_format::format_time_with_seconds;
use crate::ui_layout::wide_modal_area;

pub(crate) fn render_info_modal(f: &mut ratatui::Frame, area: Rect, app: &App) {
    let Some(selected_row) = app.selected_conversation() else {
        return;
    };

    let message_count = app.cached_message_count(&selected_row.id);

    let popup_area = wide_modal_area(area);

    f.render_widget(Clear, popup_area);

    let info_text = session_info_text(selected_row, message_count);

    let modal = Paragraph::new(info_text)
        .block(
            Block::default()
                .title(" ℹ Session Info ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(theme::MODAL_INFO)),
        )
        .wrap(Wrap { trim: true })
        .style(Style::default().bg(theme::SURFACE_DIM).fg(theme::TEXT));

    f.render_widget(modal, popup_area);
}

fn session_info_text(selected_row: &RowItem, message_count: Option<usize>) -> String {
    let created_date = format_time_with_seconds(selected_row.date_ms);
    let last_msg_date = selected_row
        .last_msg_ms
        .map(format_time_with_seconds)
        .unwrap_or_else(|| "Unknown".to_string());

    format!(
        "Session Information\n\
        \n\
        Harness: {}\n\
        ID: {}\n\
        Path: {}\n\
        File: {}\n\
        Created: {}\n\
        Last Message: {}\n\
        Message Count: {}\n\
        \n\
        Press ESC to close",
        selected_row.harness.label(),
        selected_row.id,
        if selected_row.path.is_empty() {
            "Not set"
        } else {
            &selected_row.path
        },
        selected_row.file_path,
        created_date,
        last_msg_date,
        message_count
            .map(|count| count.to_string())
            .unwrap_or_else(|| "Not loaded".to_string())
    )
}

pub(crate) fn render_help_modal(f: &mut ratatui::Frame, area: Rect, app: &App) {
    let popup_area = wide_modal_area(area);

    f.render_widget(Clear, popup_area);

    let list_section_style = if app.mode == Mode::List {
        Style::default()
            .fg(theme::SUCCESS)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(theme::TEXT_DIM)
            .add_modifier(Modifier::BOLD)
    };

    let view_section_style = if app.mode == Mode::View {
        Style::default()
            .fg(theme::SUCCESS)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(theme::TEXT_DIM)
            .add_modifier(Modifier::BOLD)
    };

    let mut lines: Vec<Line> = Vec::new();
    let shortcut_line = |key: &str, desc: &str| {
        Line::from(vec![
            Span::styled(format!("{:<16}", key), Style::default().fg(theme::PRIMARY)),
            Span::styled(desc.to_string(), Style::default().fg(theme::TEXT_DIM)),
        ])
    };

    lines.push(Line::from(Span::styled(
        "⌨ General",
        Style::default()
            .fg(theme::WARNING)
            .add_modifier(Modifier::BOLD),
    )));
    lines.push(shortcut_line("?", "Show this list of shortcuts"));
    lines.push(shortcut_line("Esc", "Close modal or cancel input"));
    lines.push(shortcut_line("Ctrl+C", "Quit immediately"));
    lines.push(shortcut_line("i", "Show session info for the selection"));
    lines.push(shortcut_line(
        ",",
        "Open settings (incl. semantic search: find sessions by meaning)",
    ));

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("📋 List Mode", list_section_style)));
    lines.push(shortcut_line("q", "Quit application"));
    lines.push(shortcut_line("Enter", "Open session / submit list search"));
    lines.push(shortcut_line("↑/↓", "Move selection"));
    lines.push(shortcut_line("PgUp/PgDn", "Page through sessions"));
    lines.push(shortcut_line("g / G", "Jump to first / last session"));
    lines.push(shortcut_line("/", "Start typing to search sessions"));
    lines.push(shortcut_line(
        "s",
        "Pick sort key (Created/Path/Last Message)",
    ));
    lines.push(shortcut_line("o", "Toggle sort order"));
    lines.push(shortcut_line(
        "H",
        "Pick harness filter (All/Claude/Codex/Droid/OpenCode)",
    ));
    lines.push(shortcut_line("f", "Filter by selected path"));
    lines.push(shortcut_line("x", "Clear filters and search"));
    lines.push(shortcut_line("w", "Toggle filesystem watcher"));
    lines.push(shortcut_line("r", "Resume session in shell"));
    lines.push(shortcut_line("t", "Transfer session to another harness"));
    lines.push(shortcut_line("*", "Star/unstar selected session"));
    lines.push(shortcut_line(
        "#",
        "Add or remove labels on selected session",
    ));
    lines.push(shortcut_line("a", "Archive/restore selected session"));
    lines.push(shortcut_line("A", "Toggle archive view"));
    lines.push(shortcut_line("d", "Duplicate selected session"));
    lines.push(shortcut_line("n", "Rename selected session"));
    lines.push(shortcut_line("p", "Change session base directory"));
    lines.push(shortcut_line("u", "Undo last archive/restore"));
    lines.push(shortcut_line("e", "Export session to HTML"));

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("💬 View Mode", view_section_style)));
    lines.push(shortcut_line("q / Esc", "Return to session list"));
    lines.push(shortcut_line("↑/↓", "Scroll conversation"));
    lines.push(shortcut_line("PgUp/PgDn", "Page conversation"));
    lines.push(shortcut_line("g / G", "Jump to top / bottom"));
    lines.push(shortcut_line("/", "Search within conversation"));
    lines.push(shortcut_line("Enter", "Jump to first search match"));
    lines.push(shortcut_line("n / N", "Next / previous match"));
    lines.push(shortcut_line("t", "Show or hide tool calls"));
    lines.push(shortcut_line("T", "Expand or collapse tool calls"));
    lines.push(shortcut_line("r", "Resume session in shell"));
    lines.push(shortcut_line("a", "Archive/restore session"));
    lines.push(shortcut_line("A", "Toggle archive view"));
    lines.push(shortcut_line("p", "Change session base directory"));
    lines.push(shortcut_line("u", "Undo last archive/restore"));
    lines.push(shortcut_line("e", "Export session to HTML"));

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Press ? or Esc to close",
        Style::default().fg(theme::TEXT_MUTED),
    )));

    let modal = Paragraph::new(lines)
        .block(
            Block::default()
                .title(" ⌨ Keyboard Shortcuts ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(theme::MODAL_HELP)),
        )
        .wrap(Wrap { trim: true })
        .style(Style::default().bg(theme::SURFACE_DIM).fg(theme::TEXT));

    f.render_widget(modal, popup_area);
}

pub(crate) fn render_picker_modal(f: &mut ratatui::Frame, area: Rect, app: &App) {
    let kind = match app.modals.picker_kind {
        Some(k) => k,
        None => return,
    };

    let (title, options): (&str, Vec<(&str, bool)>) = match kind {
        PickerKind::Sort => {
            let current = match app.list.sort_key {
                SortKey::Created => 0,
                SortKey::Path => 1,
                SortKey::LastMsg => 2,
            };
            let opts = vec![
                ("Created", current == 0),
                ("Path", current == 1),
                ("Last Message", current == 2),
            ];
            (" Sort By ", opts)
        }
        PickerKind::Harness => {
            let current = match app.harness_filter() {
                None => 0,
                Some(agent_history_lib::Harness::Claude) => 1,
                Some(agent_history_lib::Harness::Codex) => 2,
                Some(agent_history_lib::Harness::Droid) => 3,
                Some(agent_history_lib::Harness::Opencode) => 4,
                Some(agent_history_lib::Harness::Antigravity) => 5,
            };
            let opts = vec![
                ("All Harnesses", current == 0),
                ("Claude Code", current == 1),
                ("Codex", current == 2),
                ("Droid", current == 3),
                ("OpenCode", current == 4),
                ("Antigravity", current == 5),
            ];
            (" Harness ", opts)
        }
        PickerKind::Transfer => {
            let opts = app
                .transfer_targets_for_selected()
                .into_iter()
                .map(|target| (target.label(), false))
                .collect();
            (" Transfer To ", opts)
        }
    };

    let popup_area = Rect {
        x: area.width / 4,
        y: area.height / 3,
        width: area.width / 2,
        height: (options.len() as u16) + 5,
    };

    f.render_widget(Clear, popup_area);

    let mut lines: Vec<Line> = Vec::new();
    for (i, (label, is_current)) in options.iter().enumerate() {
        let selected = i == app.modals.picker_selected;
        let marker = if selected { "▸ " } else { "  " };
        let check = if *is_current { " ✓" } else { "" };
        let style = if selected {
            Style::default()
                .fg(theme::SELECTION_FG)
                .bg(theme::SELECTION_BG)
                .add_modifier(Modifier::BOLD)
        } else if *is_current {
            Style::default().fg(theme::SUCCESS)
        } else {
            Style::default().fg(theme::TEXT)
        };
        lines.push(Line::from(Span::styled(
            format!("{}{}{}", marker, label, check),
            style,
        )));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "↑/↓ navigate  Enter select  Esc cancel",
        Style::default().fg(theme::TEXT_MUTED),
    )));

    let modal = Paragraph::new(lines)
        .block(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(theme::MODAL_INFO)),
        )
        .style(Style::default().bg(theme::SURFACE_DIM).fg(theme::TEXT));

    f.render_widget(modal, popup_area);
}

pub(crate) fn render_settings_modal(f: &mut ratatui::Frame, area: Rect, app: &App) {
    let popup_area = Rect {
        x: area.width / 5,
        y: area.height / 4,
        width: (area.width * 3) / 5,
        height: area.height / 2,
    };

    f.render_widget(Clear, popup_area);

    let mut lines = vec![
        Line::from(Span::styled(
            "Configuration",
            Style::default()
                .fg(theme::WARNING)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];

    let claude_indicator = if app.modals.settings_selected_field == 0 {
        "▸ "
    } else {
        "  "
    };
    let claude_field = if app.modals.settings_selected_field == 0 {
        format!(
            "{}Claude Command: [{}]",
            claude_indicator, app.modals.settings_claude_command
        )
    } else {
        format!(
            "{}Claude Command: {}",
            claude_indicator, app.modals.settings_claude_command
        )
    };
    lines.push(Line::from(Span::styled(
        claude_field,
        if app.modals.settings_selected_field == 0 {
            Style::default().fg(theme::PRIMARY)
        } else {
            Style::default().fg(theme::TEXT_DIM)
        },
    )));

    lines.push(Line::from(""));

    let quit_indicator = if app.modals.settings_selected_field == 1 {
        "▸ "
    } else {
        "  "
    };
    let quit_text = if app.modals.settings_quit_after_launch {
        "Yes"
    } else {
        "No"
    };
    let quit_field = if app.modals.settings_selected_field == 1 {
        format!("{}Quit after launch: [{}]", quit_indicator, quit_text)
    } else {
        format!("{}Quit after launch: {}", quit_indicator, quit_text)
    };
    lines.push(Line::from(Span::styled(
        quit_field,
        if app.modals.settings_selected_field == 1 {
            Style::default().fg(theme::PRIMARY)
        } else {
            Style::default().fg(theme::TEXT_DIM)
        },
    )));

    lines.push(Line::from(""));

    let semantic_selected = app.modals.settings_selected_field == 2;
    let (semantic_state, semantic_keys) = app.semantic.describe();
    lines.push(Line::from(Span::styled(
        format!(
            "{}Semantic search: {}",
            if semantic_selected { "▸ " } else { "  " },
            semantic_state
        ),
        if semantic_selected {
            Style::default().fg(theme::PRIMARY)
        } else {
            Style::default().fg(theme::TEXT_DIM)
        },
    )));
    if semantic_selected && !semantic_keys.is_empty() {
        lines.push(Line::from(Span::styled(
            format!("    {semantic_keys}"),
            Style::default().fg(theme::TEXT_MUTED),
        )));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "↑/↓ navigate  Enter save  Esc cancel",
        Style::default().fg(theme::TEXT_MUTED),
    )));

    let modal = Paragraph::new(lines)
        .block(
            Block::default()
                .title(" ⚙ Settings ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(theme::MODAL_SETTINGS)),
        )
        .wrap(Wrap { trim: true })
        .style(Style::default().bg(theme::SURFACE_DIM).fg(theme::TEXT));

    f.render_widget(modal, popup_area);
}

#[cfg(test)]
mod tests {
    use agent_history_lib::{Harness, SessionKind};

    use super::*;

    fn row(path: &str, last_msg_ms: Option<i64>) -> RowItem {
        RowItem {
            id: "session-id".to_string(),
            harness: Harness::Claude,
            kind: SessionKind::File,
            date_ms: 0,
            path: path.to_string(),
            first_msg: String::new(),
            file_path: "/tmp/session.jsonl".to_string(),
            last_msg_ms,
        }
    }

    #[test]
    fn session_info_text_marks_empty_path_and_unloaded_messages() {
        let text = session_info_text(&row("", None), None);

        assert!(text.contains("Path: Not set"));
        assert!(text.contains("Last Message: Unknown"));
        assert!(text.contains("Message Count: Not loaded"));
    }

    #[test]
    fn session_info_text_includes_loaded_message_count() {
        let text = session_info_text(&row("/work/app", Some(1_000)), Some(42));

        assert!(text.contains("Path: /work/app"));
        assert!(text.contains("Message Count: 42"));
    }
}
