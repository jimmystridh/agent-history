use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use crate::app::{spawn_full_refresh, spawn_list_search, App};

pub(crate) fn process_background_updates(app: &mut App) -> bool {
    let mut needs_redraw = false;

    needs_redraw |= apply_sort_result(app);
    needs_redraw |= apply_list_search_result(app);
    needs_redraw |= apply_full_refresh_result(app);
    needs_redraw |= apply_first_message_results(app);
    needs_redraw |= handle_fs_refresh(app);
    needs_redraw |= app.semantic.apply_events() && app.modals.show_settings;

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
            app.apply_sorted_rows(result.value);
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
            app.apply_list_search_rows(result.value);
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
            if app.apply_full_refresh_rows(result.value) {
                spawn_list_search(app);
            }
            true
        }
        WorkerPoll::Ready(_) => false,
        WorkerPoll::Disconnected => true,
        WorkerPoll::Idle | WorkerPoll::Pending => false,
    }
}

fn apply_first_message_results(app: &mut App) -> bool {
    let results = app.drain_first_message_results();
    let needs_redraw = !results.is_empty();
    for result in results {
        app.apply_first_message_result(result);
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
