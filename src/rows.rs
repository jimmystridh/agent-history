use agent_history_lib::{ChatReader, ConversationMeta, Harness, SessionKind, SessionLocator};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::message_format::single_line_preview;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RowItem {
    pub(crate) id: String,
    pub(crate) harness: Harness,
    pub(crate) kind: SessionKind,
    pub(crate) date_ms: i64,
    pub(crate) path: String,
    pub(crate) first_msg: String,
    pub(crate) file_path: String,
    pub(crate) last_msg_ms: Option<i64>,
}

impl RowItem {
    pub(crate) fn from_meta(meta: ConversationMeta) -> Self {
        let summary_preview = meta
            .summary
            .as_ref()
            .map(|summary| single_line_preview(summary, 240))
            .unwrap_or_default();

        Self {
            id: meta.id,
            harness: meta.harness,
            kind: meta.kind,
            date_ms: meta.created_at.unwrap_or(0),
            path: meta.path.unwrap_or_default(),
            first_msg: summary_preview,
            file_path: meta.file.display().to_string(),
            last_msg_ms: meta.updated_at,
        }
    }

    pub(crate) fn locator(&self) -> SessionLocator {
        let file = PathBuf::from(&self.file_path);
        if self.kind == SessionKind::FactoryMission {
            SessionLocator::factory_mission(self.id.clone(), file)
        } else {
            SessionLocator::file_session(self.id.clone(), self.harness, file)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DisplayRow {
    Group {
        path: String,
        count: usize,
        newest_id: String,
    },
    Conversation {
        id: String,
    },
}

#[derive(Clone)]
pub(crate) struct ArchivedAction {
    pub(crate) row: RowItem,
    pub(crate) original_path: PathBuf,
    pub(crate) archived_path: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SortKey {
    Created,
    Path,
    LastMsg,
}

pub(crate) fn time_column_label(sort_key: SortKey) -> &'static str {
    match sort_key {
        SortKey::Created | SortKey::Path => "Created",
        SortKey::LastMsg => "Last Msg",
    }
}

pub(crate) fn row_time_ms(row: &RowItem, sort_key: SortKey) -> i64 {
    match sort_key {
        SortKey::LastMsg => row.last_msg_ms.unwrap_or(row.date_ms),
        SortKey::Created | SortKey::Path => row.date_ms,
    }
}

pub(crate) fn remove_row_by_id(rows: &mut Vec<RowItem>, id: &str) -> Option<RowItem> {
    rows.iter()
        .position(|row| row.id == id)
        .map(|idx| rows.remove(idx))
}

pub(crate) fn rows_matching_filter(rows: &[RowItem], filter_path: Option<&str>) -> Vec<RowItem> {
    match filter_path {
        Some(path) => rows
            .iter()
            .filter(|row| row.path == path)
            .cloned()
            .collect(),
        None => rows.to_vec(),
    }
}

pub(crate) fn build_display_rows(
    rows: &[RowItem],
    grouped_mode: bool,
    expanded_paths: &HashSet<String>,
    sort_key: SortKey,
) -> Vec<DisplayRow> {
    if !grouped_mode {
        return rows
            .iter()
            .map(|row| DisplayRow::Conversation { id: row.id.clone() })
            .collect();
    }

    let mut display_rows = Vec::new();
    let mut seen_paths: Vec<&str> = Vec::new();
    let mut groups: HashMap<&str, Vec<&RowItem>> = HashMap::new();

    for row in rows {
        let path = row.path.as_str();
        if !groups.contains_key(path) {
            seen_paths.push(path);
        }
        groups.entry(path).or_default().push(row);
    }

    for path in seen_paths {
        let Some(conversations) = groups.remove(path) else {
            continue;
        };
        let Some(newest) = conversations
            .iter()
            .max_by_key(|conversation| row_time_ms(conversation, sort_key))
        else {
            continue;
        };

        display_rows.push(DisplayRow::Group {
            path: path.to_string(),
            count: conversations.len(),
            newest_id: newest.id.clone(),
        });

        if expanded_paths.contains(path) {
            display_rows.extend(conversations.into_iter().map(|conversation| {
                DisplayRow::Conversation {
                    id: conversation.id.clone(),
                }
            }));
        }
    }

    display_rows
}

pub(crate) fn sort_rows_by(rows: &mut [RowItem], key: SortKey, desc: bool) {
    match key {
        SortKey::Created => {
            if desc {
                rows.sort_by_cached_key(|row| Reverse(row.date_ms));
            } else {
                rows.sort_by_cached_key(|row| row.date_ms);
            }
        }
        SortKey::Path => {
            if desc {
                rows.sort_by_cached_key(|row| Reverse(row.path.to_lowercase()));
            } else {
                rows.sort_by_cached_key(|row| row.path.to_lowercase());
            }
        }
        SortKey::LastMsg => {
            if desc {
                rows.sort_by_cached_key(|row| Reverse(row.last_msg_ms.unwrap_or(0)));
            } else {
                rows.sort_by_cached_key(|row| row.last_msg_ms.unwrap_or(0));
            }
        }
    }
}

pub(crate) fn load_missing_last_message_times(rows: &mut [RowItem], key: SortKey) {
    if key != SortKey::LastMsg {
        return;
    }

    for row in rows {
        if row.last_msg_ms.is_none() {
            row.last_msg_ms = ChatReader::latest_message_time_ms(&row.file_path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, path: &str, date_ms: i64, last_msg_ms: Option<i64>) -> RowItem {
        RowItem {
            id: id.to_string(),
            harness: Harness::Claude,
            kind: SessionKind::File,
            date_ms,
            path: path.to_string(),
            first_msg: format!("preview {id}"),
            file_path: format!("/tmp/{id}.jsonl"),
            last_msg_ms,
        }
    }

    #[test]
    fn display_rows_are_flat_when_grouping_is_disabled() {
        let rows = vec![
            row("a", "/work/one", 10, None),
            row("b", "/work/two", 20, None),
        ];

        let display_rows = build_display_rows(&rows, false, &HashSet::new(), SortKey::Created);

        assert_eq!(
            display_rows,
            vec![
                DisplayRow::Conversation {
                    id: rows[0].id.clone()
                },
                DisplayRow::Conversation {
                    id: rows[1].id.clone()
                }
            ]
        );
    }

    #[test]
    fn grouped_rows_preserve_first_seen_path_order() {
        let rows = vec![
            row("a", "/work/z", 10, None),
            row("b", "/work/a", 20, None),
            row("c", "/work/z", 30, None),
        ];

        let display_rows = build_display_rows(&rows, true, &HashSet::new(), SortKey::Created);

        assert!(matches!(
            &display_rows[..],
            [
                DisplayRow::Group { path: first, count: 2, .. },
                DisplayRow::Group { path: second, count: 1, .. }
            ] if first == "/work/z" && second == "/work/a"
        ));
    }

    #[test]
    fn expanded_groups_include_conversation_rows() {
        let rows = vec![
            row("a", "/work/z", 10, None),
            row("b", "/work/a", 20, None),
            row("c", "/work/z", 30, None),
        ];
        let expanded_paths = HashSet::from([String::from("/work/z")]);

        let display_rows = build_display_rows(&rows, true, &expanded_paths, SortKey::Created);

        assert_eq!(display_rows.len(), 4);
        assert!(matches!(
            &display_rows[..],
            [
                DisplayRow::Group { path, count: 2, .. },
                DisplayRow::Conversation { id: first },
                DisplayRow::Conversation { id: second },
                DisplayRow::Group { path: collapsed, count: 1, .. }
            ] if path == "/work/z"
                && first == "a"
                && second == "c"
                && collapsed == "/work/a"
        ));
    }

    #[test]
    fn group_newest_id_uses_active_time_column() {
        let rows = vec![
            row("last", "/work/app", 10, Some(100)),
            row("created", "/work/app", 20, Some(50)),
        ];

        let by_created = build_display_rows(&rows, true, &HashSet::new(), SortKey::Created);
        let by_last_msg = build_display_rows(&rows, true, &HashSet::new(), SortKey::LastMsg);

        assert!(matches!(
            &by_created[..],
            [DisplayRow::Group { newest_id, .. }]
                if newest_id == "created"
        ));
        assert!(matches!(
            &by_last_msg[..],
            [DisplayRow::Group { newest_id, .. }]
                if newest_id == "last"
        ));
    }

    #[test]
    fn rows_matching_filter_returns_all_rows_without_filter() {
        let rows = vec![
            row("a", "/work/one", 10, None),
            row("b", "/work/two", 20, None),
        ];

        assert_eq!(rows_matching_filter(&rows, None), rows);
    }

    #[test]
    fn rows_matching_filter_keeps_only_matching_paths() {
        let rows = vec![
            row("a", "/work/one", 10, None),
            row("b", "/work/two", 20, None),
            row("c", "/work/one", 30, None),
        ];

        let filtered = rows_matching_filter(&rows, Some("/work/one"));

        assert_eq!(filtered, vec![rows[0].clone(), rows[2].clone()]);
    }
}
