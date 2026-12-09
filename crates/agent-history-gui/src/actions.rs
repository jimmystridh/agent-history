//! The Session actions menu and what each item does. Items appear only when
//! the Session's Harness supports the operation.

use agent_history_lib::{
    export_html, transfer_session_with_roots, Harness, ResumeCommand, SessionOperation,
    TransferRoots,
};
use rune::{PopupAnchor, PopupItem, PopupMenu, TextEdit, Tx};

use crate::catalog::SessionKey;
use crate::state::{App, Dialog};
use crate::terminal::Terminal;
use crate::workers::ActionOutcome;

pub fn open_session_menu(s: &mut App, key: &SessionKey, anchor: PopupAnchor, tx: &mut Tx) {
    let Some(entry) = s.catalog.get(key) else {
        return;
    };
    let meta = entry.meta.clone();
    let supports = |operation| s.history().supports(&meta, operation);
    let mut menu = PopupMenu::new();
    if supports(SessionOperation::Resume) {
        let terminals = Terminal::ALL
            .into_iter()
            .filter(|terminal| terminal.is_installed())
            .map(|terminal| {
                PopupItem::new(
                    format!("resume:{}", terminal.setting()),
                    format!("Open in {}", terminal.label()),
                )
            });
        let resume = PopupMenu::new()
            .items(terminals)
            .separator()
            .item(PopupItem::new("copy-resume", "Copy resume command"));
        menu = menu.submenu("Resume", resume);
        menu = menu.separator();
    }
    if supports(SessionOperation::Rename) {
        menu = menu.item(PopupItem::new("rename", "Rename…"));
    }
    if supports(SessionOperation::Duplicate) {
        menu = menu.item(PopupItem::new("duplicate", "Duplicate"));
    }
    if supports(SessionOperation::Repath) {
        menu = menu.item(PopupItem::new("repath", "Move to directory…"));
    }
    if supports(SessionOperation::Transfer) {
        let targets = transfer_targets(meta.harness).map(|harness| {
            PopupItem::new(format!("transfer:{}", harness.badge()), harness.label())
        });
        menu = menu.submenu("Copy to", PopupMenu::new().items(targets));
    }
    if supports(SessionOperation::Archive) {
        menu = menu.separator().item(PopupItem::new("archive", "Archive"));
    }
    if supports(SessionOperation::Unarchive) {
        menu = menu
            .separator()
            .item(PopupItem::new("unarchive", "Restore from archive"));
    }
    menu = menu
        .separator()
        .item(PopupItem::new("export", "Export as HTML"))
        .item(PopupItem::new("reveal", "Show in Finder"))
        .item(PopupItem::new("copy-id", "Copy session ID"));
    let key = key.clone();
    tx.popup_menu(menu, anchor, move |s: &mut App, picked, tx| {
        if let Some(picked) = picked {
            perform(s, &key, picked, tx);
        }
    });
}

fn transfer_targets(source: Harness) -> impl Iterator<Item = Harness> {
    [Harness::Claude, Harness::Codex, Harness::Droid]
        .into_iter()
        .filter(move |h| *h != source)
}

pub fn perform(s: &mut App, key: &SessionKey, action: &str, tx: &mut Tx) {
    let Some(entry) = s.catalog.get(key) else {
        return;
    };
    let meta = entry.meta.clone();
    let title = entry.title.clone();
    match action {
        "copy-resume" => match ResumeCommand::for_session(&meta, &s.settings) {
            Ok(resume) => {
                tx.copy(resume.shell_line());
                s.toast("Resume command copied", Some(resume.shell_line()), false);
            }
            Err(error) => s.toast("Can't resume this session", Some(error.to_string()), true),
        },
        "copy-id" => {
            tx.copy(meta.id.clone());
            s.toast("Session ID copied", Some(meta.id.clone()), false);
        }
        "reveal" => {
            if let Err(error) = tx.reveal_path(&meta.file) {
                s.toast("Couldn't show the file", Some(error.to_string()), true);
            }
        }
        "rename" => {
            let mut edit = TextEdit::new(meta.title().unwrap_or_default());
            edit.anchor = 0;
            edit.focused = true;
            s.dialog = Some(Dialog::Rename {
                key: key.clone(),
                edit,
            });
        }
        "repath" => {
            let mut edit = TextEdit::new(meta.path.clone().unwrap_or_default());
            edit.focused = true;
            s.dialog = Some(Dialog::Repath {
                key: key.clone(),
                edit,
            });
        }
        "archive" => run(s, move |history| {
            let outcome = history.archive(&meta);
            outcome_of(
                outcome.map(|_| None),
                &format!("Archived “{title}”"),
                "Couldn't archive",
            )
        }),
        "unarchive" => run(s, move |history| {
            let outcome = history.unarchive(&meta);
            outcome_of(
                outcome.map(|_| None),
                &format!("Restored “{title}”"),
                "Couldn't restore",
            )
        }),
        "duplicate" => run(s, move |history| {
            let outcome = history.duplicate(&meta).map(|done| {
                Some(SessionKey {
                    harness: meta.harness,
                    id: done.id,
                })
            });
            outcome_of(
                outcome,
                &format!("Duplicated “{title}”"),
                "Couldn't duplicate",
            )
        }),
        "export" => {
            let dir = s.exports_dir();
            let opened = run_export(s, &dir, &title, &meta, tx);
            if let Err(error) = opened {
                s.toast("Couldn't export", Some(error), true);
            }
        }
        _ => {
            if let Some(setting) = action.strip_prefix("resume:") {
                if let Some(terminal) = Terminal::from_setting(setting) {
                    resume_in(s, key, terminal);
                }
            } else if let Some(badge) = action.strip_prefix("transfer:") {
                if let Some(target) = Harness::all().iter().copied().find(|h| h.badge() == badge) {
                    let roots = TransferRoots::from(&s.roots);
                    run(s, move |history| {
                        let result =
                            history
                                .get_transcript_for(&meta.locator())
                                .and_then(|transcript| {
                                    transfer_session_with_roots(&meta, &transcript, target, &roots)
                                });
                        match result {
                            Ok(done) => ActionOutcome {
                                message: format!("Copied to {}", target.label()),
                                detail: Some(format!("New session {}", done.new_id)),
                                failed: false,
                                select: None,
                                refresh: true,
                            },
                            Err(error) => failure("Couldn't copy", error.to_string()),
                        }
                    });
                }
            }
        }
    }
}

pub fn resume_in(s: &mut App, key: &SessionKey, terminal: Terminal) {
    let Some(entry) = s.catalog.get(key) else {
        return;
    };
    let resume = match ResumeCommand::for_session(&entry.meta, &s.settings) {
        Ok(resume) => resume,
        Err(error) => {
            s.toast("Can't resume this session", Some(error.to_string()), true);
            return;
        }
    };
    s.run_action(move |_| match terminal.launch(&resume) {
        Ok(()) => ActionOutcome {
            message: format!("Opened in {}", terminal.label()),
            detail: None,
            failed: false,
            select: None,
            refresh: false,
        },
        Err(error) => failure(
            &format!("Couldn't open {}", terminal.label()),
            error.to_string(),
        ),
    });
}

/// Resumes the selected Session in the preferred terminal.
pub fn resume_selected(s: &mut App) {
    let Some(key) = s.selected.clone() else {
        return;
    };
    if s.supports(&key, SessionOperation::Resume) {
        let terminal = s.terminal();
        resume_in(s, &key, terminal);
    }
}

pub fn archive_selected(s: &mut App, tx: &mut Tx) {
    let Some(key) = s.selected.clone() else {
        return;
    };
    if s.supports(&key, SessionOperation::Archive) {
        s.select_neighbour(true);
        perform(s, &key, "archive", tx);
    }
}

pub fn submit_dialog(s: &mut App) {
    let Some(dialog) = s.dialog.take() else {
        return;
    };
    match dialog {
        Dialog::Rename { key, edit } => {
            let Some(entry) = s.catalog.get(&key) else {
                return;
            };
            let meta = entry.meta.clone();
            let name = edit.text.trim().to_string();
            if name.is_empty() {
                return;
            }
            run(s, move |history| {
                let outcome = history.rename(&meta, &name);
                outcome_of(
                    outcome.map(|_| None),
                    &format!("Renamed to “{name}”"),
                    "Couldn't rename",
                )
            });
        }
        Dialog::Repath { key, edit } => {
            let Some(entry) = s.catalog.get(&key) else {
                return;
            };
            let meta = entry.meta.clone();
            let directory = edit.text.trim().to_string();
            if directory.is_empty() {
                return;
            }
            run(s, move |history| {
                let outcome = history.repath(&meta, &directory).map(|done| {
                    Some(SessionKey {
                        harness: meta.harness,
                        id: done.id,
                    })
                });
                outcome_of(outcome, &format!("Moved to {directory}"), "Couldn't move")
            });
        }
        Dialog::Settings(_) => {}
    }
}

fn run_export(
    s: &mut App,
    dir: &std::path::Path,
    title: &str,
    meta: &agent_history_lib::ConversationMeta,
    tx: &mut Tx,
) -> Result<(), String> {
    let transcript = s
        .history()
        .get_transcript_for(&meta.locator())
        .map_err(|e| e.to_string())?;
    let file = export_html(
        dir,
        title,
        meta.path.as_deref().unwrap_or_default(),
        &transcript,
    )
    .map_err(|e| e.to_string())?;
    tx.open_path(&file).map_err(|e| e.to_string())?;
    s.toast("Exported", Some(file.display().to_string()), false);
    Ok(())
}

fn run(
    s: &App,
    work: impl FnOnce(&agent_history_lib::AgentHistory) -> ActionOutcome + Send + 'static,
) {
    s.run_action(work);
}

fn outcome_of(
    result: agent_history_lib::Result<Option<SessionKey>>,
    success: &str,
    failure_title: &str,
) -> ActionOutcome {
    match result {
        Ok(select) => ActionOutcome {
            message: success.to_string(),
            detail: None,
            failed: false,
            select,
            refresh: true,
        },
        Err(error) => failure(failure_title, error.to_string()),
    }
}

fn failure(title: &str, detail: String) -> ActionOutcome {
    ActionOutcome {
        message: title.to_string(),
        detail: Some(detail),
        failed: true,
        select: None,
        refresh: false,
    }
}
