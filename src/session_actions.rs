use agent_history_lib::{
    copy_session, open_in_claude_desktop, ConversationMeta, Destination, SessionKind, TransferRoots,
};
use anyhow::{anyhow, Result};
use std::path::PathBuf;
use std::time::Instant;

use crate::app::{spawn_full_refresh, spawn_list_search, App};
use crate::message_format::single_line_preview;
use crate::rows::{ArchivedAction, DisplayRow, RowItem};

pub(crate) fn archive_selected_session(app: &mut App) -> Result<()> {
    let selected_row = selected_conversation(app, "archive")?;
    let original_path = PathBuf::from(&selected_row.file_path);
    let outcome = app
        .history()
        .archive(&meta_from_row(&selected_row, app.is_viewing_archive()))
        .map_err(|e| anyhow!("{}", e))?;

    app.remove_session_from_rows(&selected_row.id);
    app.set_last_archived(ArchivedAction {
        row: selected_row,
        original_path,
        archived_path: outcome.file,
    });

    Ok(())
}

pub(crate) fn unarchive_selected_session(app: &mut App) -> Result<()> {
    let selected_row = selected_conversation(app, "unarchive")?;
    let archived_path = PathBuf::from(&selected_row.file_path);
    let outcome = app
        .history()
        .unarchive(&meta_from_row(&selected_row, app.is_viewing_archive()))
        .map_err(|e| anyhow!("{}", e))?;

    app.remove_session_from_rows(&selected_row.id);
    app.set_last_archived(ArchivedAction {
        row: selected_row,
        original_path: outcome.file,
        archived_path,
    });

    Ok(())
}

pub(crate) fn duplicate_selected_session(app: &mut App) -> Result<()> {
    let selected_row = selected_conversation(app, "duplicate")?;
    app.history()
        .duplicate(&meta_from_row(&selected_row, app.is_viewing_archive()))
        .map_err(|e| anyhow!("{}", e))?;

    spawn_full_refresh(app);

    Ok(())
}

pub(crate) fn transfer_selected_session(app: &mut App, destination: Destination) -> Result<()> {
    let selected_row = selected_conversation(app, "transfer")?;
    let messages = app
        .load_messages_for_row(&selected_row)
        .ok_or_else(|| anyhow!("Failed to load selected session messages"))?;
    let meta = meta_from_row(&selected_row, app.is_viewing_archive());
    let roots = TransferRoots::from(app.roots());

    let result = copy_session(&meta, &messages, destination, &roots)
        .map_err(|error| anyhow!("{}", error))?;
    let new_row = RowItem {
        id: result.new_id.clone(),
        harness: result.target_harness,
        kind: match destination {
            Destination::ClaudeDesktop => SessionKind::ClaudeDesktop,
            _ => SessionKind::File,
        },
        date_ms: meta.created_at.unwrap_or(selected_row.date_ms),
        path: selected_row.path.clone(),
        first_msg: selected_row.first_msg.clone(),
        file_path: result.new_path.display().to_string(),
        last_msg_ms: None,
    };

    let target_is_visible = !app.is_viewing_archive()
        && app
            .harness_filter()
            .is_none_or(|filter| filter == result.target_harness);
    if target_is_visible {
        let inserted_visible_row = app.insert_session_row(new_row);
        if inserted_visible_row {
            select_display_row_for_session(app, &result.new_id, &selected_row.path);
        } else if !app.list.search_query.is_empty() {
            spawn_list_search(app);
        }
    }

    let handed = result
        .desktop_link
        .as_deref()
        .filter(|_| app.hands_copies_to_desktop_app())
        .map(open_in_claude_desktop);
    app.set_status_message(match handed {
        Some(Err(error)) => format!(
            "Copied {} as {}, but the Claude desktop app didn't open it ({error}); it shows there after the app restarts",
            selected_row.id, result.new_id
        ),
        Some(Ok(())) => format!(
            "Copied {} as {}; opening it in the Claude desktop app",
            selected_row.id, result.new_id
        ),
        None => format!(
            "Copied {} to {} as {}",
            selected_row.id,
            destination.label(),
            result.new_id
        ),
    });

    Ok(())
}

pub(crate) fn rename_selected_session(app: &mut App) -> Result<()> {
    let selected_row = selected_conversation(app, "rename")?;
    let outcome = app
        .history()
        .rename(
            &meta_from_row(&selected_row, app.is_viewing_archive()),
            &app.rename_query,
        )
        .map_err(|e| anyhow!("{}", e))?;

    app.workers.last_renamed = Some((outcome.file, Instant::now()));

    let preview = single_line_preview(&app.rename_query, 240);

    app.set_row_first_msg(&selected_row.id, &preview);

    Ok(())
}

pub(crate) fn repath_selected_session(app: &mut App) -> Result<()> {
    let selected_row = selected_conversation(app, "repath")?;
    let new_cwd = app.repath_query.trim().to_string();
    let outcome = app
        .history()
        .repath(
            &meta_from_row(&selected_row, app.is_viewing_archive()),
            &new_cwd,
        )
        .map_err(|e| anyhow!("{}", e))?;

    app.workers
        .last_renamed
        .replace((outcome.file.clone(), Instant::now()));

    let new_file_path_str = outcome.file.to_string_lossy().to_string();

    app.set_row_path(&selected_row.id, &new_cwd, &new_file_path_str);

    app.rebuild_display_rows();
    select_display_row_for_session(app, &selected_row.id, &new_cwd);

    Ok(())
}

/// Reverses the last archive or unarchive by applying the opposite operation.
pub(crate) fn undo_last_archive(app: &mut App) -> Result<()> {
    let action = app
        .last_archived()
        .ok_or_else(|| anyhow!("No archived session to undo"))?;
    let history = app.history();
    let was_archive = !app.is_viewing_archive();
    let mut meta = meta_from_row(&action.row, was_archive);
    let outcome = if was_archive {
        meta.file = action.archived_path.clone();
        history.unarchive(&meta)
    } else {
        meta.file = action.original_path.clone();
        history.archive(&meta)
    }
    .map_err(|e| anyhow!("{}", e))?;

    let mut row = action.row.clone();
    row.file_path = outcome.file.display().to_string();
    let inserted_visible_row = app.insert_session_row(row);
    if inserted_visible_row {
        select_display_row_for_session(app, &action.row.id, &action.row.path);
    } else if !app.list.search_query.is_empty() {
        spawn_list_search(app);
    }

    app.adjust_selection_after_change();
    app.clear_last_archived();

    Ok(())
}

fn select_display_row_for_session(app: &mut App, id: &str, path: &str) -> bool {
    if let Some(index) = display_index_for_session(&app.list.display_rows, id, path) {
        app.list.selected = index;
        if app.list.top > app.list.selected {
            app.list.top = app.list.selected;
        }
        true
    } else {
        false
    }
}

fn display_index_for_session(display_rows: &[DisplayRow], id: &str, path: &str) -> Option<usize> {
    display_rows
        .iter()
        .position(|row| matches!(row, DisplayRow::Conversation { id: row_id } if row_id == id))
        .or_else(|| {
            display_rows
                .iter()
                .position(|row| matches!(row, DisplayRow::Group { path: group_path, .. } if group_path == path))
        })
}

fn selected_conversation(app: &App, action: &str) -> Result<RowItem> {
    match app.list.display_rows.get(app.list.selected) {
        Some(DisplayRow::Conversation { id }) => app
            .row_by_id(id)
            .cloned()
            .ok_or_else(|| anyhow!("Selected session is missing from visible rows")),
        Some(DisplayRow::Group { .. }) => Err(anyhow!("Cannot {} a group header", action)),
        None => Err(anyhow!("No session selected")),
    }
}

fn meta_from_row(row: &RowItem, archived: bool) -> ConversationMeta {
    ConversationMeta {
        id: row.id.clone(),
        harness: row.harness,
        path: (!row.path.is_empty()).then(|| row.path.clone()),
        created_at: (row.date_ms != 0).then_some(row.date_ms),
        updated_at: row.last_msg_ms,
        file: PathBuf::from(&row.file_path),
        summary: (!row.first_msg.is_empty()).then(|| row.first_msg.clone()),
        custom_title: None,
        kind: row.kind,
        git_branch: None,
        model: None,
        archived,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_index_prefers_visible_conversation() {
        let rows = vec![
            DisplayRow::Group {
                path: "/work/app".to_string(),
                count: 1,
                newest_id: "session".to_string(),
            },
            DisplayRow::Conversation {
                id: "session".to_string(),
            },
        ];

        assert_eq!(
            display_index_for_session(&rows, "session", "/work/app"),
            Some(1)
        );
    }

    #[test]
    fn display_index_falls_back_to_group_header() {
        let rows = vec![DisplayRow::Group {
            path: "/work/app".to_string(),
            count: 1,
            newest_id: "session".to_string(),
        }];

        assert_eq!(
            display_index_for_session(&rows, "session", "/work/app"),
            Some(0)
        );
    }

    #[test]
    fn display_index_returns_none_when_session_and_group_are_hidden() {
        let rows = vec![DisplayRow::Group {
            path: "/work/other".to_string(),
            count: 1,
            newest_id: "other".to_string(),
        }];

        assert_eq!(
            display_index_for_session(&rows, "session", "/work/app"),
            None
        );
    }
}
