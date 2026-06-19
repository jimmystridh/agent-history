use ratatui::layout::Rect;

use crate::app::App;
use crate::rows::{DisplayRow, RowItem};

pub(crate) fn ensure_first_msgs(app: &mut App, area: Rect) {
    if app.list.display_rows.is_empty() {
        return;
    }

    let body_height = area.height.saturating_sub(4) as usize;
    let candidates = visible_preview_candidates(
        &app.list.display_rows,
        &app.list.rows,
        app.list.top,
        body_height,
    );
    for row in candidates {
        app.queue_first_msg_request(row);
    }
}

fn visible_preview_candidates(
    display_rows: &[DisplayRow],
    rows: &[RowItem],
    top: usize,
    visible_height: usize,
) -> Vec<RowItem> {
    let end = top.saturating_add(visible_height).min(display_rows.len());
    display_rows
        .get(top..end)
        .unwrap_or_default()
        .iter()
        .filter_map(|display_row| match display_row {
            DisplayRow::Conversation { id } => rows.iter().find(|row| &row.id == id).cloned(),
            DisplayRow::Group { newest_id, .. } => {
                rows.iter().find(|row| &row.id == newest_id).cloned()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use agent_history_lib::{Harness, SessionKind};
    use std::collections::HashSet;

    use super::*;
    use crate::rows::{build_display_rows, SortKey};

    fn row(id: &str, path: &str, date_ms: i64, last_msg_ms: Option<i64>) -> RowItem {
        RowItem {
            id: id.to_string(),
            harness: Harness::Claude,
            kind: SessionKind::File,
            date_ms,
            path: path.to_string(),
            first_msg: String::new(),
            file_path: format!("/tmp/{id}.jsonl"),
            last_msg_ms,
        }
    }

    #[test]
    fn visible_candidates_use_conversation_display_rows_directly() {
        let rows = vec![row("a", "/work/a", 10, None), row("b", "/work/b", 20, None)];
        let display_rows = vec![
            DisplayRow::Conversation {
                id: rows[0].id.clone(),
            },
            DisplayRow::Conversation {
                id: rows[1].id.clone(),
            },
        ];

        let candidates = visible_preview_candidates(&display_rows, &rows, 1, 1);

        assert_eq!(candidate_ids(&candidates), vec!["b"]);
    }

    #[test]
    fn visible_candidates_pick_group_newest_by_active_sort_key() {
        let rows = vec![
            row("created", "/work/app", 20, Some(50)),
            row("last", "/work/app", 10, Some(100)),
        ];
        let by_created = build_display_rows(&rows, true, &HashSet::new(), SortKey::Created);
        let by_last_msg = build_display_rows(&rows, true, &HashSet::new(), SortKey::LastMsg);

        let created = visible_preview_candidates(&by_created, &rows, 0, 1);
        let last_msg = visible_preview_candidates(&by_last_msg, &rows, 0, 1);

        assert_eq!(candidate_ids(&created), vec!["created"]);
        assert_eq!(candidate_ids(&last_msg), vec!["last"]);
    }

    #[test]
    fn visible_candidates_only_scan_visible_display_rows() {
        let rows = vec![
            row("hidden", "/work/hidden", 10, None),
            row("visible", "/work/visible", 20, None),
            row("after", "/work/after", 30, None),
        ];
        let display_rows = rows
            .iter()
            .map(|row| DisplayRow::Conversation { id: row.id.clone() })
            .collect::<Vec<_>>();

        let candidates = visible_preview_candidates(&display_rows, &rows, 1, 1);

        assert_eq!(candidate_ids(&candidates), vec!["visible"]);
    }

    fn candidate_ids(candidates: &[RowItem]) -> Vec<&str> {
        candidates.iter().map(|row| row.id.as_str()).collect()
    }
}
