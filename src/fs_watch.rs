use notify::{RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;

pub(crate) fn spawn_project_watcher(projects: &Path) -> Option<Receiver<Vec<PathBuf>>> {
    if !projects.exists() {
        return None;
    }

    let projects = projects.to_path_buf();
    let (ping_tx, ping_rx) = mpsc::channel();
    thread::spawn(move || {
        let (txn, rxn) = mpsc::channel::<Result<notify::Event, notify::Error>>();
        let mut watcher =
            notify::recommended_watcher(move |res: Result<notify::Event, notify::Error>| {
                let _ = txn.send(res);
            })
            .ok();
        if let Some(watcher) = watcher.as_mut() {
            let _ = watcher.watch(&projects, RecursiveMode::Recursive);
            while let Ok(event_result) = rxn.recv() {
                if let Ok(event) = event_result {
                    let _ = ping_tx.send(event.paths);
                }
            }
        }
    });

    Some(ping_rx)
}
