use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use crate::app::{spawn_full_refresh, spawn_list_search, App};
use crate::first_message::FirstMsgResult;
use crate::rows::RowItem;

pub(crate) fn process_background_updates(app: &mut App) -> bool {
    let mut needs_redraw = false;

    needs_redraw |= apply_sort_result(app);
    needs_redraw |= apply_list_search_result(app);
    needs_redraw |= apply_full_refresh_result(app);
    needs_redraw |= apply_first_message_results(app);
    needs_redraw |= handle_fs_refresh(app);

    needs_redraw
}

enum WorkerPoll<T> {
    Idle,
    Pending,
    Ready(T),
    Disconnected,
}

fn poll_worker_result<T>(
    receiver: &mut Option<Receiver<T>>,
    in_progress: &mut bool,
) -> WorkerPoll<T> {
    let Some(rx) = receiver.as_ref() else {
        return WorkerPoll::Idle;
    };

    let poll_result = rx.try_recv();
    match poll_result {
        Ok(value) => {
            *receiver = None;
            *in_progress = false;
            WorkerPoll::Ready(value)
        }
        Err(TryRecvError::Empty) => WorkerPoll::Pending,
        Err(TryRecvError::Disconnected) => {
            *receiver = None;
            *in_progress = false;
            WorkerPoll::Disconnected
        }
    }
}

fn apply_sort_result(app: &mut App) -> bool {
    match poll_worker_result(
        &mut app.workers.sort_rx,
        &mut app.workers.sorting_in_progress,
    ) {
        WorkerPoll::Ready(result) if result.generation == app.workers.sort_generation => {
            app.list.rows = result.value;
            app.rebuild_display_rows();
            true
        }
        WorkerPoll::Ready(_) => false,
        WorkerPoll::Disconnected => true,
        WorkerPoll::Idle | WorkerPoll::Pending => false,
    }
}

fn apply_list_search_result(app: &mut App) -> bool {
    match poll_worker_result(
        &mut app.workers.list_search_rx,
        &mut app.workers.list_search_in_progress,
    ) {
        WorkerPoll::Ready(result) if result.generation == app.workers.list_search_generation => {
            app.list.rows = result.value;
            app.list.selected = 0;
            app.list.top = 0;
            app.rebuild_display_rows();
            true
        }
        WorkerPoll::Ready(_) => false,
        WorkerPoll::Disconnected => true,
        WorkerPoll::Idle | WorkerPoll::Pending => false,
    }
}

fn apply_full_refresh_result(app: &mut App) -> bool {
    match poll_worker_result(
        &mut app.workers.update_rx,
        &mut app.workers.updating_in_progress,
    ) {
        WorkerPoll::Ready(result) if result.generation == app.workers.update_generation => {
            let mut new_rows: Vec<RowItem> = result
                .value
                .into_iter()
                .filter(|row| Path::new(&row.file_path).exists())
                .collect();
            preserve_loaded_first_messages(app, &mut new_rows);

            app.list.all_rows = new_rows;

            if app.list.search_query.is_empty() {
                app.sync_rows_from_all();
                app.restore_list_position();
            } else {
                app.clear_pending_list_position();
                spawn_list_search(app);
                app.list.selected = 0;
                app.list.top = 0;
            }

            app.first_msg_pending
                .retain(|id| app.list.all_rows.iter().any(|row| &row.id == id));
            true
        }
        WorkerPoll::Ready(_) => false,
        WorkerPoll::Disconnected => true,
        WorkerPoll::Idle | WorkerPoll::Pending => false,
    }
}

fn preserve_loaded_first_messages(app: &App, new_rows: &mut [RowItem]) {
    for new_row in new_rows {
        if new_row.first_msg.is_empty() {
            if let Some(old_row) = app.list.all_rows.iter().find(|row| row.id == new_row.id) {
                if !old_row.first_msg.is_empty() {
                    new_row.first_msg = old_row.first_msg.clone();
                }
            }
        }
    }
}

fn apply_first_message_results(app: &mut App) -> bool {
    let mut needs_redraw = false;
    let mut channel_disconnected = false;

    if let Some(rx) = &app.first_msg_rx {
        loop {
            match rx.try_recv() {
                Ok(result) => {
                    let FirstMsgResult {
                        id,
                        first_msg,
                        messages,
                    } = result;
                    app.first_msg_pending.remove(&id);
                    if !messages.is_empty() {
                        app.messages_cache.insert(id.clone(), messages);
                    }
                    if let Some(first) = first_msg {
                        if let Some(row) = app.list.all_rows.iter_mut().find(|row| row.id == id) {
                            row.first_msg = first.clone();
                        }
                        if let Some(row) = app.list.rows.iter_mut().find(|row| row.id == id) {
                            row.first_msg = first;
                        }
                    }
                    needs_redraw = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    channel_disconnected = true;
                    needs_redraw = true;
                    break;
                }
            }
        }
    }

    if channel_disconnected {
        app.first_msg_rx = None;
    }

    needs_redraw
}

fn handle_fs_refresh(app: &mut App) -> bool {
    if let Some(prx) = &app.workers.fs_ping_rx {
        let mut got_events = false;
        let mut ignore_all = false;

        while let Ok(paths) = prx.try_recv() {
            got_events = true;
            if let Some((renamed_path, time)) = &app.workers.last_renamed {
                if time.elapsed() < Duration::from_secs(2) {
                    if paths.iter().any(|path| path == renamed_path) {
                        ignore_all = true;
                    }
                } else {
                    app.workers.last_renamed = None;
                }
            }
        }

        if got_events && !ignore_all {
            app.workers.fs_debounce_until = Some(Instant::now() + Duration::from_millis(500));
        }
    }

    if let Some(debounce_until) = app.workers.fs_debounce_until {
        if Instant::now() >= debounce_until && !app.workers.updating_in_progress {
            app.workers.fs_debounce_until = None;
            spawn_full_refresh(app);
            return true;
        }
    }

    false
}
