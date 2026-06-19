use agent_history_lib::Harness;
use anyhow::Result;
use std::path::Path;

use crate::app::App;
use crate::session_resume::resume_session;
use crate::terminal_session::TerminalSession;

pub(crate) enum ResumeFlow {
    Continue,
    Redraw,
    Quit,
}

pub(crate) fn handle_resume_request(
    app: &mut App,
    terminal: &mut TerminalSession,
) -> Result<ResumeFlow> {
    let Some((harness, session_id, session_path)) = app.resume_session_request.take() else {
        return Ok(ResumeFlow::Continue);
    };

    if is_droid_mission(app, harness, &session_id) {
        eprintln!("Cannot resume a Droid mission (missions are autonomous).");
        return Ok(ResumeFlow::Redraw);
    }

    terminal.suspend_for_shell()?;

    let result = resume_session(
        harness,
        &session_id,
        &session_path,
        &app.modals.settings_claude_command,
    );

    match result {
        Ok(_) if app.modals.settings_quit_after_launch => {
            write_cd_file_if_requested(&session_path);
            Ok(ResumeFlow::Quit)
        }
        Ok(_) => {
            terminal.resume_after_shell()?;
            Ok(ResumeFlow::Redraw)
        }
        Err(error) => {
            eprintln!("Failed to resume session: {}", error);
            Err(error)
        }
    }
}

fn is_droid_mission(app: &App, harness: Harness, session_id: &str) -> bool {
    harness == Harness::Droid
        && app
            .list
            .rows
            .iter()
            .find(|row| row.id == session_id)
            .map(|row| row.is_mission)
            .unwrap_or(false)
}

fn write_cd_file_if_requested(session_path: &str) {
    if !session_path.is_empty() && Path::new(session_path).exists() {
        if let Ok(cd_file) = std::env::var("__AGENT_HISTORY_CD_FILE__") {
            let _ = std::fs::write(cd_file, session_path);
        }
    }
}
