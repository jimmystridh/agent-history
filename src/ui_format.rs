use agent_history_lib::Harness;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::theme;

pub(crate) fn harness_color(harness: Harness) -> Color {
    match harness {
        Harness::Claude => Color::Rgb(249, 226, 175),
        Harness::Codex => Color::Rgb(166, 227, 161),
        Harness::Droid => Color::Rgb(203, 166, 247),
        Harness::Opencode => Color::Rgb(137, 220, 235),
        Harness::Antigravity => Color::Rgb(137, 180, 250),
    }
}

pub(crate) fn format_time(ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let dt = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
        .unwrap_or(chrono::DateTime::<chrono::Utc>::UNIX_EPOCH);
    let local_dt = dt.with_timezone(&chrono::Local);
    local_dt.format("%Y-%m-%d %H:%M").to_string()
}

pub(crate) fn format_time_with_seconds(ms: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "Unknown".to_string())
}

pub(crate) fn highlight_current_line(lines: &[Line<'static>], idx: usize) -> Vec<Line<'static>> {
    let mut out = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().cloned().enumerate() {
        if i == idx {
            let mut new_spans: Vec<Span> = Vec::with_capacity(line.spans.len());
            for span in line.spans.iter() {
                let mut style: Style = span.style;
                style.bg = Some(theme::HIGHLIGHT);
                style.fg = Some(theme::HIGHLIGHT_FG);
                new_spans.push(Span {
                    content: span.content.clone(),
                    style,
                });
            }
            out.push(Line::from(new_spans));
        } else {
            out.push(line);
        }
    }
    out
}
