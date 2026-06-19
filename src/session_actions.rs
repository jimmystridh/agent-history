use agent_history_lib::{
    archive_root_dir, archive_session, duplicate_session, rename_session as lib_rename_session,
    repath_session as lib_repath_session, unarchive_session, Harness,
};
use anyhow::{anyhow, Result};
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use crate::app::{spawn_full_refresh, spawn_list_search, App};
use crate::message_format::single_line_preview;
use crate::rows::{remove_row_by_id, sort_rows_by, ArchivedAction, DisplayRow, RowItem};

pub(crate) fn archive_selected_session(app: &mut App) -> Result<()> {
    let selected_row = selected_conversation(app, "archive")?;
    require_claude_session(&selected_row, "Archive")?;

    let original_path = PathBuf::from(&selected_row.file_path);
    let action =
        archive_session(&original_path, &app.projects_dir).map_err(|e| anyhow!("{}", e))?;

    app.messages_cache.remove(&selected_row.id);
    app.first_msg_pending.remove(&selected_row.id);
    let _ = remove_row_by_id(&mut app.list.all_rows, &selected_row.id);
    let _ = remove_row_by_id(&mut app.list.rows, &selected_row.id);

    app.rebuild_display_rows();
    adjust_selection_after_change(app);

    app.last_archived = Some(ArchivedAction {
        row: selected_row,
        original_path: action.original_path,
        archived_path: action.new_path,
    });

    Ok(())
}

pub(crate) fn unarchive_selected_session(app: &mut App) -> Result<()> {
    let selected_row = selected_conversation(app, "unarchive")?;

    let archived_path = PathBuf::from(&selected_row.file_path);
    let archive_dir = archive_root_dir(&app.base_projects_dir);
    let action = unarchive_session(&archived_path, &archive_dir, &app.base_projects_dir)
        .map_err(|e| anyhow!("{}", e))?;

    app.messages_cache.remove(&selected_row.id);
    app.first_msg_pending.remove(&selected_row.id);
    let _ = remove_row_by_id(&mut app.list.all_rows, &selected_row.id);
    let _ = remove_row_by_id(&mut app.list.rows, &selected_row.id);

    app.rebuild_display_rows();
    adjust_selection_after_change(app);

    app.last_archived = Some(ArchivedAction {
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

pub(crate) fn rename_selected_session(app: &mut App) -> Result<()> {
    let selected_row = selected_conversation(app, "rename")?;
    require_claude_session(&selected_row, "Rename")?;

    let original_path = PathBuf::from(&selected_row.file_path);
    lib_rename_session(&original_path, &app.rename_query).map_err(|e| anyhow!("{}", e))?;

    app.workers.last_renamed = Some((original_path, Instant::now()));

    let preview = single_line_preview(&app.rename_query, 240);

    if let Some(row) = app
        .list
        .all_rows
        .iter_mut()
        .find(|r| r.id == selected_row.id)
    {
        row.first_msg = preview.clone();
    }
    if let Some(row) = app.list.rows.iter_mut().find(|r| r.id == selected_row.id) {
        row.first_msg = preview;
    }

    Ok(())
}

pub(crate) fn repath_selected_session(app: &mut App) -> Result<()> {
    let selected_row = selected_conversation(app, "repath")?;
    require_claude_session(&selected_row, "Repath")?;

    let original_file_path = PathBuf::from(&selected_row.file_path);
    let new_cwd = app.repath_query.trim().to_string();
    let action = lib_repath_session(&original_file_path, &new_cwd, &app.projects_dir)
        .map_err(|e| anyhow!("{}", e))?;

    app.workers
        .last_renamed
        .replace((action.new_path.clone(), Instant::now()));

    let new_path_str = new_cwd.clone();
    let new_file_path_str = action.new_path.to_string_lossy().to_string();

    if let Some(row) = app
        .list
        .all_rows
        .iter_mut()
        .find(|r| r.id == selected_row.id)
    {
        row.path = new_path_str.clone();
        row.file_path = new_file_path_str.clone();
    }
    if let Some(row) = app.list.rows.iter_mut().find(|r| r.id == selected_row.id) {
        row.path = new_path_str;
        row.file_path = new_file_path_str;
    }

    app.rebuild_display_rows();
    select_display_row_for_session(app, &selected_row.id, &new_cwd);

    Ok(())
}

pub(crate) fn undo_last_archive(app: &mut App) -> Result<()> {
    let action = match app.last_archived.clone() {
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

    app.messages_cache.remove(&action.row.id);

    app.list.all_rows.push(action.row.clone());
    sort_rows_by(
        &mut app.list.all_rows,
        app.list.sort_key,
        app.list.sort_desc,
    );

    if app.list.search_query.is_empty() {
        let include_row = match &app.list.filter_path {
            Some(fp) => action.row.path == *fp,
            None => true,
        };
        if include_row {
            app.list.rows.push(action.row.clone());
            sort_rows_by(&mut app.list.rows, app.list.sort_key, app.list.sort_desc);
            app.rebuild_display_rows();
            select_display_row_for_session(app, &action.row.id, &action.row.path);
        }
    } else {
        spawn_list_search(app);
    }

    adjust_selection_after_change(app);
    app.last_archived = None;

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

fn adjust_selection_after_change(app: &mut App) {
    let row_count = app.list.display_rows.len();
    if row_count == 0 {
        app.list.selected = 0;
        app.list.top = 0;
        return;
    }

    if app.list.selected >= row_count {
        app.list.selected = row_count - 1;
    }

    if app.list.top > app.list.selected {
        app.list.top = app.list.selected;
    }

    let max_top = row_count.saturating_sub(1);
    if app.list.top > max_top {
        app.list.top = max_top;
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
