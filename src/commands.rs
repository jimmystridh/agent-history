use anyhow::Result;

use crate::app::App;
use crate::session_actions::{
    archive_selected_session, unarchive_selected_session, undo_last_archive,
};
use crate::terminal_session::AppTerminal;

pub(crate) enum SharedCommand {
    CloseInfo,
    OpenHelp,
    OpenInfo,
    ResumeSelected,
    ArchiveOrRestore { return_to_list: bool },
    ToggleArchiveView { return_to_list: bool },
    UndoLastArchive,
    ExportSelected,
    StartRepath,
}

pub(crate) fn execute_shared_command(
    app: &mut App,
    terminal: &mut AppTerminal,
    command: SharedCommand,
) -> Result<()> {
    match command {
        SharedCommand::CloseInfo => {
            app.close_info_modal();
            crossterm::execute!(terminal.backend_mut(), crossterm::event::EnableMouseCapture)?;
        }
        SharedCommand::OpenHelp => {
            if app.modals.show_info {
                crossterm::execute!(terminal.backend_mut(), crossterm::event::EnableMouseCapture)?;
            }
            app.open_help_modal();
        }
        SharedCommand::OpenInfo => {
            app.open_info_modal();
            crossterm::execute!(
                terminal.backend_mut(),
                crossterm::event::DisableMouseCapture
            )?;
        }
        SharedCommand::ResumeSelected => app.request_resume_selected(),
        SharedCommand::ArchiveOrRestore { return_to_list } => {
            let result = if app.is_viewing_archive() {
                unarchive_selected_session(app)
            } else {
                archive_selected_session(app)
            };
            match result {
                Ok(()) if return_to_list => app.reset_view_state(),
                Ok(()) => {}
                Err(error) => {
                    let action = if app.is_viewing_archive() {
                        "restore"
                    } else {
                        "archive"
                    };
                    eprintln!("Failed to {} session: {}", action, error);
                }
            }
        }
        SharedCommand::ToggleArchiveView { return_to_list } => {
            if return_to_list {
                app.reset_view_state();
            }
            app.toggle_archive_view();
        }
        SharedCommand::UndoLastArchive => {
            if let Err(error) = undo_last_archive(app) {
                eprintln!("Failed to undo archive: {}", error);
            }
        }
        SharedCommand::ExportSelected => export_selected_session(app),
        SharedCommand::StartRepath => app.start_repath_selected(),
    }

    Ok(())
}

fn export_selected_session(app: &mut App) {
    let Some(row) = app.selected_conversation().cloned() else {
        return;
    };
    let Some(messages) = app.load_messages_for_row(&row) else {
        return;
    };
    let Ok(dir) = std::env::current_dir() else {
        return;
    };
    if let Ok(path) =
        agent_history_lib::export_html(&dir.join("exports"), &row.id, &row.path, &messages)
    {
        let _ = open::that(path);
    }
}
