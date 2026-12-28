//! The Session actions menu and what each item does. Items appear only when
//! the Session's Harness supports the operation.

use agent_history_lib::{
    export_html, open_in_claude_desktop, Destination, ResumeCommand, SessionOperation, SessionScope,
};
use rune::{PopupAnchor, PopupItem, PopupMenu, TextEdit, Tx};

use crate::catalog::SessionKey;
use crate::shortcuts::{menu_hint, Command};
use crate::state::{App, Dialog, Undo};
use crate::workers::ActionOutcome;
use agent_history_lib::Terminal;

pub fn open_session_menu(s: &mut App, key: &SessionKey, anchor: PopupAnchor, tx: &mut Tx) {
    let Some(menu) = session_menu(s, key) else {
        return;
    };
    let key = key.clone();
    tx.popup_menu(menu, anchor, move |s: &mut App, picked, tx| {
        if let Some(picked) = picked {
            perform(s, &key, picked, tx);
        }
    });
}

/// The actions the Session supports. While another app has it open or its
/// agent is still running, the ones that change it are greyed out under a
/// line saying why.
fn session_menu(s: &App, key: &SessionKey) -> Option<PopupMenu> {
    let meta = s.catalog.get(key)?.meta.clone();
    let supports = |operation| s.history().supports(&meta, operation);
    let blocker = s.blocker(key);
    let change = |id: &str, label: &str| PopupItem::new(id, label).enabled(blocker.is_none());
    let preferred = s.terminal();
    let mut menu = PopupMenu::new()
        .item(PopupItem::new("tab", "Open in tab"))
        .item(PopupItem::new(
            "split",
            if s.selected.as_ref() == Some(key) && s.split.other.is_some() {
                "Keep focused session"
            } else {
                "Open in split view"
            },
        ))
        .separator();
    if let Some(blocker) = blocker {
        menu = menu
            .item(PopupItem::new("open-elsewhere", blocker.reason("change it")).enabled(false))
            .separator();
    }
    let star = if s.is_starred(key) {
        "Remove star"
    } else {
        "Star"
    };
    let labels = s
        .labels
        .labels()
        .iter()
        .map(|label| {
            PopupItem::new(format!("label:{}", label.name), label.name.clone())
                .checked(s.labels.has(key.harness, &key.id, &label.name))
        })
        .collect::<Vec<_>>();
    let mut label_menu = PopupMenu::new().items(labels);
    if !s.labels.labels().is_empty() {
        label_menu = label_menu.separator();
    }
    label_menu = label_menu.item(PopupItem::new("labels", "New label…"));
    menu = menu
        .item(hinted(PopupItem::new("star", star), Command::Star))
        .submenu("Labels", label_menu)
        .separator();
    if supports(SessionOperation::Resume) {
        let terminals = Terminal::ALL
            .into_iter()
            .filter(|terminal| terminal.is_installed())
            .map(|terminal| {
                let item = PopupItem::new(
                    format!("resume:{}", terminal.setting()),
                    format!("Open in {}", terminal.label()),
                );
                if terminal == preferred {
                    hinted(item, Command::Resume)
                } else {
                    item
                }
            });
        let resume = PopupMenu::new().items(terminals).separator().item(hinted(
            PopupItem::new("copy-resume", "Copy resume command"),
            Command::CopyResume,
        ));
        menu = menu.submenu("Resume", resume);
        menu = menu.separator();
    }
    if supports(SessionOperation::Rename) {
        menu = menu.item(hinted(change("rename", "Rename…"), Command::Rename));
    }
    if supports(SessionOperation::Duplicate) {
        menu = menu.item(change("duplicate", "Duplicate"));
    }
    if supports(SessionOperation::Repath) {
        menu = menu.item(hinted(
            change("repath", "Move to directory…"),
            Command::Repath,
        ));
    }
    if supports(SessionOperation::Transfer) {
        menu = menu.submenu("Copy to", copy_to_menu(&meta));
    }
    if supports(SessionOperation::Archive) {
        menu = menu
            .separator()
            .item(hinted(change("archive", "Archive"), Command::Archive));
    }
    if supports(SessionOperation::Unarchive) {
        menu = menu.separator().item(hinted(
            change("unarchive", "Restore from archive"),
            Command::Archive,
        ));
    }
    if s.semantic.is_on() {
        menu = menu
            .separator()
            .item(PopupItem::new("similar", "Find similar sessions"));
    }
    menu = menu
        .separator()
        .item(hinted(
            PopupItem::new("export", "Export as HTML"),
            Command::Export,
        ))
        .item(hinted(
            PopupItem::new("reveal", "Show in Finder"),
            Command::Reveal,
        ))
        .item(PopupItem::new("copy-id", "Copy session ID"));
    Some(menu)
}

fn hinted(item: PopupItem, command: Command) -> PopupItem {
    match menu_hint(command) {
        Some(shortcut) => item.key_equivalent(shortcut),
        None => item,
    }
}

fn copy_to_menu(meta: &agent_history_lib::ConversationMeta) -> PopupMenu {
    let targets = Destination::offered_for(meta)
        .into_iter()
        .map(|destination| {
            PopupItem::new(
                format!("transfer:{}", destination.setting()),
                destination.label(),
            )
        });
    PopupMenu::new().items(targets)
}

/// The Copy to choices on their own, as `T` opens them beside the row.
pub fn open_copy_to_menu(s: &mut App, key: &SessionKey, anchor: PopupAnchor, tx: &mut Tx) {
    if !s.supports(key, SessionOperation::Transfer) {
        return;
    }
    let Some(entry) = s.catalog.get(key) else {
        return;
    };
    let menu = copy_to_menu(&entry.meta);
    let key = key.clone();
    tx.popup_menu(menu, anchor, move |s: &mut App, picked, tx| {
        if let Some(picked) = picked {
            perform(s, &key, picked, tx);
        }
    });
}

#[cfg(test)]
pub fn session_menu_for_tests(s: &App, key: &SessionKey) -> PopupMenu {
    session_menu(s, key).expect("a menu for a listed session")
}

pub fn perform(s: &mut App, key: &SessionKey, action: &str, tx: &mut Tx) {
    let Some(entry) = s.catalog.get(key) else {
        return;
    };
    let meta = entry.meta.clone();
    let title = entry.title.clone();
    match action {
        "tab" => s.open_tab(key.clone()),
        "split" => s.compare_with(key.clone()),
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
        "star" => s.toggle_star(key),
        "similar" => s.find_similar(key),
        "labels" => s.open_label_picker(key),
        _ if action.starts_with("label:") => s.toggle_label(key, &action["label:".len()..]),
        "archive" => {
            let undo = Undo {
                key: key.clone(),
                title: title.clone(),
                from: SessionScope::Archive,
            };
            run(s, move |history| {
                let outcome = history.archive(&meta);
                with_undo(
                    outcome_of(
                        outcome.map(|_| None),
                        &format!("Archived “{title}”"),
                        "Couldn't archive",
                    ),
                    undo,
                )
            })
        }
        "unarchive" => {
            let undo = Undo {
                key: key.clone(),
                title: title.clone(),
                from: SessionScope::Live,
            };
            run(s, move |history| {
                let outcome = history.unarchive(&meta);
                with_undo(
                    outcome_of(
                        outcome.map(|_| None),
                        &format!("Restored “{title}”"),
                        "Couldn't restore",
                    ),
                    undo,
                )
            })
        }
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
            } else if let Some(setting) = action.strip_prefix("transfer:") {
                if let Some(target) = Destination::from_setting(setting) {
                    let hands_to_desktop_app = s.demo.is_none();
                    run(s, move |history| {
                        let done = match history.copy_session(&meta, target) {
                            Ok(done) => done,
                            Err(error) => return failure("Couldn't copy", error.to_string()),
                        };
                        let handed = done
                            .desktop_link
                            .as_deref()
                            .filter(|_| hands_to_desktop_app)
                            .map(open_in_claude_desktop);
                        match handed {
                            Some(Err(error)) => ActionOutcome {
                                message: "Copied, but the Claude desktop app didn't open it".into(),
                                detail: Some(format!(
                                    "{error}. It shows there after the app restarts."
                                )),
                                failed: true,
                                select: None,
                                refresh: true,
                                undo: None,
                            },
                            Some(Ok(())) => ActionOutcome {
                                message: format!("Copied to {}", target.label()),
                                detail: Some("Opening it in the Claude desktop app".into()),
                                failed: false,
                                select: None,
                                refresh: true,
                                undo: None,
                            },
                            None => ActionOutcome {
                                message: format!("Copied to {}", target.label()),
                                detail: Some(format!("New session {}", done.new_id)),
                                failed: false,
                                select: None,
                                refresh: true,
                                undo: None,
                            },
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
            undo: None,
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

/// Stars or unstars the selected Session.
pub fn star_selected(s: &mut App) {
    if let Some(key) = s.selected.clone() {
        s.toggle_star(&key);
    }
}

pub fn label_selected(s: &mut App) {
    if let Some(key) = s.selected.clone() {
        s.open_label_picker(&key);
    }
}

/// Reverses the archive or restore toast `id` (or the newest one) offers to
/// undo: the Session goes back where it was, and opens again if it was
/// archived.
pub fn undo(s: &mut App, toast: Option<u64>) {
    let Some(undo) = s.take_undo(toast) else {
        return;
    };
    s.run_action(move |history| {
        let found = history
            .list_sessions_in_scope(undo.from, Some(undo.key.harness))
            .into_iter()
            .find(|meta| meta.id == undo.key.id);
        let Some(meta) = found else {
            return failure(
                "Couldn't undo",
                format!("“{}” is no longer where it was moved to", undo.title),
            );
        };
        match undo.from {
            SessionScope::Archive => outcome_of(
                history.unarchive(&meta).map(|_| Some(undo.key.clone())),
                &format!("Restored “{}”", undo.title),
                "Couldn't undo",
            ),
            SessionScope::Live => outcome_of(
                history.archive(&meta).map(|_| None),
                &format!("Archived “{}” again", undo.title),
                "Couldn't undo",
            ),
        }
    });
}

/// The archive (or restore) button on a sidebar row. When the Session can't
/// be changed right now, says why instead of doing nothing.
pub fn press_archive_button(
    s: &mut App,
    key: &SessionKey,
    operation: SessionOperation,
    tx: &mut Tx,
) {
    let (verb, action) = if operation == SessionOperation::Archive {
        ("archive", "archive")
    } else {
        ("restore", "unarchive")
    };
    if let Some(blocker) = s.blocker(key) {
        s.toast(
            &format!("Can't {verb} this session"),
            Some(blocker.reason(verb)),
            true,
        );
        return;
    }
    if s.selected.as_ref() == Some(key) {
        s.select_neighbour(true);
    }
    perform(s, key, action, tx);
}

/// Archives the selected Session, or restores it while the archive is
/// showing.
pub fn archive_selected(s: &mut App, tx: &mut Tx) {
    let Some(key) = s.selected.clone() else {
        return;
    };
    let operation = if s.scope == SessionScope::Archive {
        SessionOperation::Unarchive
    } else {
        SessionOperation::Archive
    };
    if s.supports(&key, operation) {
        press_archive_button(s, &key, operation, tx);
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
        Dialog::Settings(_) | Dialog::Shortcuts => {}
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
            undo: None,
        },
        Err(error) => failure(failure_title, error.to_string()),
    }
}

fn with_undo(outcome: ActionOutcome, undo: Undo) -> ActionOutcome {
    if outcome.failed {
        return outcome;
    }
    ActionOutcome {
        undo: Some(undo),
        ..outcome
    }
}

fn failure(title: &str, detail: String) -> ActionOutcome {
    ActionOutcome {
        message: title.to_string(),
        detail: Some(detail),
        failed: true,
        select: None,
        refresh: false,
        undo: None,
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use agent_history_lib::{AgentHistory, ConversationMeta, Harness};
    use rune::{Runtime, TextEdit};

    use super::*;
    use crate::state::{Dialog, Toast};

    fn demo() -> Runtime<App> {
        rune::App::new(crate::spec(|| crate::demo_app(false)))
            .headless_runtime((1280.0, 820.0), rune::Env::new(true, 1.0))
    }

    fn key_titled(rt: &Runtime<App>, title: &str) -> SessionKey {
        rt.state
            .catalog
            .entries()
            .find(|entry| entry.title.contains(title))
            .map(|entry| entry.key())
            .unwrap_or_else(|| panic!("no demo session titled {title:?}"))
    }

    fn act(rt: &mut Runtime<App>, key: &SessionKey, action: &str) {
        let (key, action) = (key.clone(), action.to_string());
        rt.update(move |s, tx| perform(s, &key, &action, tx));
    }

    fn answer_dialog(rt: &mut Runtime<App>, text: &str) {
        let text = text.to_string();
        rt.update(move |s, _| {
            match &mut s.dialog {
                Some(Dialog::Rename { edit, .. } | Dialog::Repath { edit, .. }) => {
                    *edit = TextEdit::new(text)
                }
                other => panic!("expected a text dialog, got {}", other.is_some()),
            }
            submit_dialog(s);
        });
    }

    /// The toast the action ends with, once its worker reports back.
    fn outcome(rt: &mut Runtime<App>) -> Toast {
        let deadline = Instant::now() + Duration::from_secs(10);
        let shown = rt.state.toasts.last().map(|toast| toast.id);
        loop {
            rt.update(|s, _| {
                s.drain();
            });
            if let Some(toast) = rt.state.toasts.last().filter(|t| Some(t.id) != shown) {
                let toast = toast.clone();
                assert!(!toast.failed, "{}: {:?}", toast.title, toast.detail);
                return toast;
            }
            assert!(Instant::now() < deadline, "the action never reported back");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn fresh(rt: &Runtime<App>) -> AgentHistory {
        AgentHistory::with_roots(rt.state.roots.clone())
    }

    fn live(rt: &Runtime<App>, harness: Harness) -> Vec<ConversationMeta> {
        fresh(rt).list_sessions(Some(harness))
    }

    #[test]
    fn codex_sessions_rename_duplicate_and_archive() {
        let mut rt = demo();
        let key = key_titled(&rt, "Fix flaky webhook signature test");
        assert_eq!(key.harness, Harness::Codex);
        let before = live(&rt, Harness::Codex).len();

        act(&mut rt, &key, "rename");
        answer_dialog(&mut rt, "Webhook clock fix");
        outcome(&mut rt);
        let renamed = live(&rt, Harness::Codex)
            .into_iter()
            .find(|m| m.id == key.id)
            .unwrap();
        assert_eq!(renamed.title(), Some("Webhook clock fix"));

        act(&mut rt, &key, "duplicate");
        outcome(&mut rt);
        assert_eq!(
            live(&rt, Harness::Codex).len(),
            before + 1,
            "a copy is listed"
        );

        act(&mut rt, &key, "archive");
        outcome(&mut rt);
        assert!(
            live(&rt, Harness::Codex).iter().all(|m| m.id != key.id),
            "archived sessions leave the list"
        );
        let archived = fresh(&rt).list_archived_sessions(Some(Harness::Codex));
        assert!(
            archived.iter().any(|m| m.id == key.id),
            "and show up in the archive"
        );
    }

    #[test]
    fn archiving_the_open_session_opens_its_neighbour() {
        let mut rt = demo();
        let key = key_titled(&rt, "Fix flaky webhook signature test");
        let chosen = key.clone();
        rt.update(move |s, _| s.select(chosen));

        act(&mut rt, &key, "archive");
        outcome(&mut rt);
        rt.update(|s, _| s.reload_catalog_now());

        let open = rt.state.open.as_ref().map(|open| open.key.clone());
        assert!(open.is_some(), "another session opens in its place");
        assert_ne!(open, Some(key), "the archived session is no longer shown");
        assert_eq!(rt.state.selected, open, "and is the one selected");
    }

    #[test]
    fn sessions_open_in_codex_offer_no_changes() {
        let mut rt = demo();
        let key = key_titled(&rt, "Fix flaky webhook signature test");
        let enabled = |rt: &Runtime<App>, id: &str| {
            session_menu(&rt.state, &key)
                .expect("menu")
                .find(id)
                .map(|item| item.is_enabled())
        };
        assert_eq!(enabled(&rt, "archive"), Some(true));
        assert_eq!(enabled(&rt, "open-elsewhere"), None);

        let lock = rt
            .state
            .roots
            .codex_home
            .join("thread-writer-locks")
            .join(format!("{}.lock", key.id));
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        let held = std::fs::File::create(&lock).unwrap();
        fs2::FileExt::lock_exclusive(&held).unwrap();
        let hovered = key.clone();
        rt.update(move |s, _| s.hover_row(&hovered, true));

        for change in ["rename", "duplicate", "repath", "archive"] {
            assert_eq!(enabled(&rt, change), Some(false), "{change} while open");
        }
        assert_eq!(enabled(&rt, "open-elsewhere"), Some(false), "says why");
        assert_eq!(enabled(&rt, "export"), Some(true), "reading still works");
    }

    #[test]
    fn archive_button_on_a_session_open_in_codex_says_why() {
        let mut rt = demo();
        let key = key_titled(&rt, "Fix flaky webhook signature test");
        let lock = rt
            .state
            .roots
            .codex_home
            .join("thread-writer-locks")
            .join(format!("{}.lock", key.id));
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        let held = std::fs::File::create(&lock).unwrap();
        fs2::FileExt::lock_exclusive(&held).unwrap();
        let pressed = key.clone();
        rt.update(move |s, tx| {
            s.hover_row(&pressed, true);
            press_archive_button(s, &pressed, SessionOperation::Archive, tx);
        });

        let toast = rt
            .state
            .toasts
            .last()
            .expect("a toast explains the refusal");
        assert!(toast.failed);
        assert_eq!(toast.title, "Can't archive this session");
        assert_eq!(
            toast.detail.as_deref(),
            Some("Open in Codex: close it there to archive")
        );
        assert!(
            live(&rt, Harness::Codex).iter().any(|m| m.id == key.id),
            "the session stays where it is"
        );
    }

    fn starred_keys(rt: &Runtime<App>) -> Vec<SessionKey> {
        let items = rt.state.items();
        let starred_header = items.iter().position(
            |item| matches!(item, crate::catalog::SidebarItem::Group { title, .. } if title == "Starred"),
        );
        let Some(start) = starred_header else {
            return Vec::new();
        };
        items[start + 1..]
            .iter()
            .map_while(|item| match item {
                crate::catalog::SidebarItem::Session(key) => Some(key.clone()),
                crate::catalog::SidebarItem::Group { .. } => None,
            })
            .collect()
    }

    #[test]
    fn stars_lead_the_list_survive_archiving_and_persist() {
        let mut rt = demo();
        let key = key_titled(&rt, "Fix flaky webhook signature test");
        assert!(starred_keys(&rt).is_empty(), "no Starred section yet");

        let chosen = key.clone();
        rt.update(move |s, _| s.toggle_star(&chosen));
        assert_eq!(starred_keys(&rt), std::slice::from_ref(&key));
        assert!(
            fresh(&rt).stars().is_starred(key.harness, &key.id),
            "kept for other frontends"
        );
        assert_eq!(
            rt.state
                .items()
                .iter()
                .filter(|item| item.key() == key.row_key())
                .count(),
            1,
            "shown once, in the Starred section only"
        );

        act(&mut rt, &key, "archive");
        outcome(&mut rt);
        rt.update(|s, _| s.reload_catalog_now());
        assert!(
            starred_keys(&rt).is_empty(),
            "Starred shows live sessions only"
        );
        assert!(rt.state.is_starred(&key), "but the star is kept");

        rt.update(|s, _| crate::actions::undo(s, None));
        let restored = outcome(&mut rt);
        assert!(restored.title.starts_with("Restored"), "{}", restored.title);
        rt.update(|s, _| s.reload_catalog_now());
        assert_eq!(
            starred_keys(&rt),
            std::slice::from_ref(&key),
            "back in Starred"
        );
        assert_eq!(rt.state.selected.as_ref(), Some(&key), "and open again");

        let chosen = key.clone();
        rt.update(move |s, _| s.toggle_star(&chosen));
        assert!(starred_keys(&rt).is_empty());
        assert!(!fresh(&rt).stars().is_starred(key.harness, &key.id));
    }

    #[test]
    fn archiving_offers_undo_once() {
        let mut rt = demo();
        let key = key_titled(&rt, "Retry billing client on 503");
        act(&mut rt, &key, "archive");
        let deadline = Instant::now() + Duration::from_secs(10);
        while rt.state.toasts.is_empty() {
            rt.update(|s, _| {
                s.drain();
            });
            assert!(Instant::now() < deadline, "the archive never reported back");
            std::thread::sleep(Duration::from_millis(20));
        }
        let toast = rt.state.toasts.last().unwrap().clone();
        assert_eq!(
            toast.undo.as_ref().map(|undo| &undo.key),
            Some(&key),
            "the toast can undo it"
        );
        let first = rt.state.take_undo(None);
        assert!(first.is_some());
        assert!(rt.state.take_undo(None).is_none(), "an Undo is used once");
    }

    #[test]
    fn antigravity_conversations_rename() {
        let mut rt = demo();
        let key = rt
            .state
            .catalog
            .entries()
            .find(|entry| entry.meta.harness == Harness::Antigravity)
            .map(|entry| entry.key())
            .expect("an Antigravity conversation");
        assert!(rt.state.supports(&key, SessionOperation::Rename));
        assert!(!rt.state.supports(&key, SessionOperation::Duplicate));

        act(&mut rt, &key, "rename");
        answer_dialog(&mut rt, "Retry policy review");
        let done = outcome(&mut rt);
        assert!(done.title.starts_with("Renamed"), "{}", done.title);
        assert_eq!(
            live(&rt, Harness::Antigravity)[0].title(),
            Some("Retry policy review")
        );
    }

    #[test]
    fn antigravity_conversations_archive_with_their_sub_agents_and_undo() {
        use agent_history_lib::fixtures::antigravity::CHILD_ID;
        let mut rt = demo();
        let key = rt
            .state
            .catalog
            .entries()
            .find(|entry| entry.meta.harness == Harness::Antigravity)
            .map(|entry| entry.key())
            .expect("an Antigravity conversation");
        assert!(rt.state.supports(&key, SessionOperation::Archive));
        let menu = session_menu(&rt.state, &key).expect("menu");
        assert!(
            menu.find("open-elsewhere").is_none(),
            "an idle conversation"
        );

        act(&mut rt, &key, "archive");
        assert!(outcome(&mut rt).undo.is_some(), "the toast can undo it");
        assert!(live(&rt, Harness::Antigravity).is_empty());
        let archived = fresh(&rt).list_archived_sessions(Some(Harness::Antigravity));
        assert_eq!(archived.len(), 1, "{archived:?}");
        assert_eq!(archived[0].id, key.id);
        let child = rt
            .state
            .roots
            .gemini_home
            .join("antigravity-cli/annotations")
            .join(format!("{CHILD_ID}.pbtxt"));
        assert!(
            std::fs::read_to_string(child).is_ok_and(|text| text.starts_with("archived:true")),
            "its sub-agent conversation goes along"
        );

        rt.update(|s, _| crate::actions::undo(s, None));
        let restored = outcome(&mut rt);
        assert!(restored.title.starts_with("Restored"), "{}", restored.title);
        assert_eq!(live(&rt, Harness::Antigravity)[0].id, key.id);
    }

    #[test]
    fn menus_offer_star_and_remove_star() {
        let mut rt = demo();
        let key = key_titled(&rt, "Fix flaky webhook signature test");
        let title = |rt: &Runtime<App>| {
            session_menu(&rt.state, &key)
                .expect("menu")
                .find("star")
                .map(|item| item.title().to_string())
        };
        assert_eq!(title(&rt).as_deref(), Some("Star"));
        let chosen = key.clone();
        rt.update(move |s, tx| perform(s, &chosen, "star", tx));
        assert_eq!(title(&rt).as_deref(), Some("Remove star"));
    }

    fn press(rt: &mut Runtime<App>, key: rune::Key, mods: rune::Mods) {
        rt.key(rune::KeyEvent { key, mods });
        rt.frame(1.0 / 60.0);
    }

    fn typed(rt: &mut Runtime<App>, text: &str) {
        press(rt, rune::Key::Text(text.into()), rune::Mods::default());
    }

    fn cmd_backspace(rt: &mut Runtime<App>) {
        let mods = rune::Mods {
            cmd: true,
            logo: true,
            ..rune::Mods::default()
        };
        press(rt, rune::Key::Backspace, mods);
    }

    fn select(rt: &mut Runtime<App>, key: &SessionKey) {
        let chosen = key.clone();
        rt.update(move |s, _| s.select(chosen));
    }

    #[test]
    fn a_archives_the_selected_session_and_u_brings_it_back() {
        let mut rt = demo();
        let key = key_titled(&rt, "Fix flaky webhook signature test");
        select(&mut rt, &key);

        typed(&mut rt, "a");
        let archived = outcome(&mut rt);
        assert!(archived.undo.is_some(), "archiving by key offers Undo too");
        assert!(live(&rt, Harness::Codex).iter().all(|m| m.id != key.id));

        typed(&mut rt, "u");
        outcome(&mut rt);
        assert!(
            live(&rt, Harness::Codex).iter().any(|m| m.id == key.id),
            "U undoes the archive"
        );
    }

    #[test]
    fn cmd_backspace_restores_while_the_archive_is_showing() {
        let mut rt = demo();
        let key = key_titled(&rt, "Fix flaky webhook signature test");
        select(&mut rt, &key);
        cmd_backspace(&mut rt);
        outcome(&mut rt);

        rt.update(|s, _| s.set_scope(SessionScope::Archive));
        rt.update(|s, _| s.reload_catalog_now());
        select(&mut rt, &key);
        cmd_backspace(&mut rt);
        let restored = outcome(&mut rt);
        assert!(restored.title.starts_with("Restored"), "{}", restored.title);
        assert!(live(&rt, Harness::Codex).iter().any(|m| m.id == key.id));
    }

    #[test]
    fn session_keys_leave_text_fields_alone() {
        let mut rt = demo();
        let key = key_titled(&rt, "Fix flaky webhook signature test");
        select(&mut rt, &key);
        typed(&mut rt, "n");
        assert!(
            matches!(rt.state.dialog, Some(Dialog::Rename { .. })),
            "N opens Rename"
        );

        cmd_backspace(&mut rt);
        typed(&mut rt, "a");
        std::thread::sleep(Duration::from_millis(200));
        rt.update(|s, _| {
            s.drain();
        });
        assert!(rt.state.toasts.is_empty(), "nothing was archived");
        assert!(matches!(rt.state.dialog, Some(Dialog::Rename { .. })));
        assert!(live(&rt, Harness::Codex).iter().any(|m| m.id == key.id));
    }

    #[test]
    fn question_mark_opens_the_shortcut_sheet() {
        let mut rt = demo();
        typed(&mut rt, "?");
        assert!(matches!(rt.state.dialog, Some(Dialog::Shortcuts)));
    }

    #[test]
    fn menu_items_show_their_shortcuts() {
        let rt = demo();
        let key = key_titled(&rt, "Fix flaky webhook signature test");
        let menu = session_menu(&rt.state, &key).expect("menu");
        let hint = |id: &str| {
            menu.find(id)
                .and_then(|item| item.key_equivalent_shortcut())
                .map(|shortcut| shortcut.to_string())
        };
        assert_eq!(hint("archive").as_deref(), Some("super+backspace"));
        assert_eq!(hint("star").as_deref(), Some("super+d"));
        assert_eq!(hint("rename").as_deref(), Some("n"));
        assert_eq!(hint("copy-resume").as_deref(), Some("shift+super+c"));
    }

    #[test]
    fn claude_sessions_move_and_copy_to_codex() {
        let mut rt = demo();
        let key = key_titled(&rt, "Retry billing client on 503");
        assert_eq!(key.harness, Harness::Claude);
        let codex_before = live(&rt, Harness::Codex).len();
        let elsewhere = tempfile::tempdir().unwrap();
        let elsewhere = elsewhere
            .path()
            .canonicalize()
            .unwrap()
            .display()
            .to_string();

        act(&mut rt, &key, "repath");
        answer_dialog(&mut rt, &elsewhere);
        outcome(&mut rt);
        let moved = live(&rt, Harness::Claude);
        assert!(
            moved
                .iter()
                .any(|m| m.path.as_deref() == Some(elsewhere.as_str())),
            "the session now runs in {elsewhere}"
        );

        let moved_key = moved
            .iter()
            .find(|m| m.path.as_deref() == Some(elsewhere.as_str()))
            .map(|m| SessionKey {
                harness: Harness::Claude,
                id: m.id.clone(),
            })
            .unwrap();
        rt.update(|s, _| s.load_now());
        act(
            &mut rt,
            &moved_key,
            &format!("transfer:{}", Destination::Codex.setting()),
        );
        let copied = outcome(&mut rt);
        assert!(copied.title.contains("Codex"), "{}", copied.title);
        assert_eq!(live(&rt, Harness::Codex).len(), codex_before + 1);
    }

    #[test]
    fn copies_can_go_to_either_claude_history() {
        let mut rt = demo();
        let key = key_titled(&rt, "Fix flaky webhook signature test");
        let menu = session_menu_for_tests(&rt.state, &key);
        let offered: Vec<&str> = Destination::ALL
            .iter()
            .map(|d| d.setting())
            .filter(|setting| menu.find(&format!("transfer:{setting}")).is_some())
            .collect();
        assert_eq!(offered, ["claude", "claude-desktop", "droid"]);

        let folder = tempfile::tempdir().unwrap();
        let moved = folder.path().display().to_string();
        rt.update(move |s, _| {
            let entry = s.catalog.get_mut_for_tests(&key).unwrap();
            entry.meta.path = Some(moved);
        });
        let key = key_titled(&rt, "Fix flaky webhook signature test");
        act(&mut rt, &key, "transfer:claude-desktop");
        let copied = outcome(&mut rt);
        assert_eq!(copied.title, "Copied to Claude Code (desktop app)");
        let new_id = copied
            .detail
            .as_deref()
            .and_then(|detail| detail.strip_prefix("New session "))
            .expect("demo copies are not handed to the real app")
            .to_string();
        rt.update(|s, _| s.load_now());
        assert!(
            rt.state
                .catalog
                .entries()
                .any(|entry| entry.meta.id == new_id && entry.meta.harness == Harness::Claude),
            "the copy is in Claude Code's history, where the app takes it from"
        );
    }

    #[test]
    fn exports_write_an_html_file() {
        let mut rt = demo();
        let key = key_titled(&rt, "Retry billing client on 503");

        act(&mut rt, &key, "export");

        let toast = rt
            .state
            .toasts
            .last()
            .cloned()
            .expect("export reports at once");
        assert!(!toast.failed, "{:?}", toast.detail);
        let file = std::path::PathBuf::from(toast.detail.expect("the exported file"));
        let html = std::fs::read_to_string(&file).unwrap();
        assert!(
            html.contains("Retry billing client"),
            "the export carries the title"
        );
    }
}
