use agent_history_lib::{
    archive_root_dir, archive_session, duplicate_session, rename_session as lib_rename_session,
    repath_session as lib_repath_session, transfer_session_with_roots, unarchive_session,
    ConversationMeta, Harness, SessionKind, TransferRoots,
};
use anyhow::{anyhow, Result};
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use crate::app::{spawn_full_refresh, spawn_list_search, App};
use crate::message_format::single_line_preview;
use crate::rows::{ArchivedAction, DisplayRow, RowItem};

pub(crate) fn archive_selected_session(app: &mut App) -> Result<()> {
    let selected_row = selected_conversation(app, "archive")?;
    require_claude_session(&selected_row, "Archive")?;

    let original_path = PathBuf::from(&selected_row.file_path);
    let action =
        archive_session(&original_path, app.projects_dir()).map_err(|e| anyhow!("{}", e))?;

    app.remove_session_from_rows(&selected_row.id);
    app.set_last_archived(ArchivedAction {
        row: selected_row,
        original_path: action.original_path,
        archived_path: action.new_path,
    });

    Ok(())
}

pub(crate) fn unarchive_selected_session(app: &mut App) -> Result<()> {
    let selected_row = selected_conversation(app, "unarchive")?;

    let archived_path = PathBuf::from(&selected_row.file_path);
    let archive_dir = archive_root_dir(app.base_projects_dir());
    let action = unarchive_session(&archived_path, &archive_dir, app.base_projects_dir())
        .map_err(|e| anyhow!("{}", e))?;

    app.remove_session_from_rows(&selected_row.id);
    app.set_last_archived(ArchivedAction {
        row: selected_row,
        original_path: action.new_path,
        archived_path: action.original_path,
    });

    Ok(())
}

pub(crate) fn duplicate_selected_session(app: &mut App) -> Result<()> {
    let selected_row = selected_conversation(app, "duplicate")?;
    require_claude_session(&selected_row, "Duplicate")?;

    let original_path = PathBuf::from(&selected_row.file_path);
    let summary = if selected_row.first_msg.is_empty() {
        None
    } else {
        Some(selected_row.first_msg.as_str())
    };
    duplicate_session(&original_path, summary).map_err(|e| anyhow!("{}", e))?;

    spawn_full_refresh(app);

    Ok(())
}

pub(crate) fn transfer_selected_session(app: &mut App, target_harness: Harness) -> Result<()> {
    let selected_row = selected_conversation(app, "transfer")?;
    let messages = app
        .load_messages_for_row(&selected_row)
        .ok_or_else(|| anyhow!("Failed to load selected session messages"))?;
    let meta = meta_from_row(&selected_row);
    let mut roots = TransferRoots::discover();
    roots.claude_projects_dir = app.base_projects_dir().clone();

    let result = transfer_session_with_roots(&meta, &messages, target_harness, &roots)
        .map_err(|error| anyhow!("{}", error))?;
    let new_row = RowItem {
        id: result.new_id.clone(),
        harness: result.target_harness,
        kind: SessionKind::File,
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

    app.set_status_message(format!(
        "Transferred {} to {} as {}",
        selected_row.id,
        result.target_harness.label(),
        result.new_id
    ));

    Ok(())
}

pub(crate) fn rename_selected_session(app: &mut App) -> Result<()> {
    let selected_row = selected_conversation(app, "rename")?;
    require_claude_session(&selected_row, "Rename")?;

    let original_path = PathBuf::from(&selected_row.file_path);
    lib_rename_session(&original_path, &app.rename_query).map_err(|e| anyhow!("{}", e))?;

    app.workers.last_renamed = Some((original_path, Instant::now()));

    let preview = single_line_preview(&app.rename_query, 240);

    app.set_row_first_msg(&selected_row.id, &preview);

    Ok(())
}

pub(crate) fn repath_selected_session(app: &mut App) -> Result<()> {
    let selected_row = selected_conversation(app, "repath")?;
    require_claude_session(&selected_row, "Repath")?;

    let original_file_path = PathBuf::from(&selected_row.file_path);
    let new_cwd = app.repath_query.trim().to_string();
    let action = lib_repath_session(&original_file_path, &new_cwd, app.projects_dir())
        .map_err(|e| anyhow!("{}", e))?;

    app.workers
        .last_renamed
        .replace((action.new_path.clone(), Instant::now()));

    let new_path_str = new_cwd.clone();
    let new_file_path_str = action.new_path.to_string_lossy().to_string();

    app.set_row_path(&selected_row.id, &new_path_str, &new_file_path_str);

    app.rebuild_display_rows();
    select_display_row_for_session(app, &selected_row.id, &new_cwd);

    Ok(())
}

pub(crate) fn undo_last_archive(app: &mut App) -> Result<()> {
    let action = match app.last_archived() {
        Some(action) => action,
        None => return Err(anyhow!("No archived session to undo")),
    };

    if !action.archived_path.exists() {
        return Err(anyhow!(
            "Archived file missing: {}",
            action.archived_path.display()
        ));
    }

    if action.original_path.exists() {
        return Err(anyhow!(
            "Original path already exists: {}",
            action.original_path.display()
        ));
    }

    if let Some(parent) = action.original_path.parent() {
        fs::create_dir_all(parent)?;
    }

    fs::rename(&action.archived_path, &action.original_path)?;

    let inserted_visible_row = app.insert_session_row(action.row.clone());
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

fn meta_from_row(row: &RowItem) -> ConversationMeta {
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
    }
}

fn require_claude_session(row: &RowItem, operation: &str) -> Result<()> {
    if row.harness == Harness::Claude {
        return Ok(());
    }

    Err(anyhow!(
        "{} is only supported for Claude Code sessions (selected: {})",
        operation,
        row.harness
    ))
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
