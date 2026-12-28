//! What listing reads from the head of each session file, kept per file so
//! relisting a large history only parses the files written since.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::SystemTime;

/// A file's modification time and length; its head is re-read when either
/// changes.
pub(crate) type FileStamp = (SystemTime, u64);

pub(crate) struct HeadCache<T> {
    changed: AtomicBool,
    heads: Mutex<HashMap<PathBuf, (FileStamp, Option<T>)>>,
}

impl<T: Clone + Send> HeadCache<T> {
    pub(crate) fn new() -> Self {
        Self {
            changed: AtomicBool::new(false),
            heads: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn changed(&self) -> bool {
        self.changed.load(Ordering::Relaxed)
    }

    pub(crate) fn snapshot(&self) -> Vec<(FileStamp, T)> {
        let heads = self.heads.lock().unwrap_or_else(|e| e.into_inner());
        self.changed.store(false, Ordering::Relaxed);
        heads
            .values()
            .filter_map(|(stamp, head)| Some((*stamp, head.clone()?)))
            .collect()
    }

    pub(crate) fn seed(&self, entries: Vec<(FileStamp, T)>, file: impl Fn(&T) -> &Path) {
        let mut heads = self.heads.lock().unwrap_or_else(|e| e.into_inner());
        for (stamp, head) in entries {
            heads
                .entry(file(&head).to_owned())
                .or_insert((stamp, Some(head)));
        }
    }

    /// Keep discovery order. A cached head is never a source of membership:
    /// even after a restart we must find the file and verify its stamp.
    pub(crate) fn read_all(
        &self,
        files: impl IntoIterator<Item = PathBuf>,
        read: impl Fn(&Path) -> Option<T> + Sync,
    ) -> Vec<T> {
        let mut heads = self.heads.lock().unwrap_or_else(|e| e.into_inner());
        let mut seen = HashSet::new();
        let mut pending = Vec::new();
        let mut out = Vec::new();
        for path in files {
            let Some(stamp) = stamp(&path) else {
                continue;
            };
            let head = match heads.get(&path) {
                Some((cached, head)) if *cached == stamp => head.clone(),
                _ => {
                    pending.push((out.len(), path.clone(), stamp));
                    None
                }
            };
            seen.insert(path);
            out.push(head);
        }
        let mut changed = false;
        heads.retain(|path, (_, head)| {
            let keep = seen.contains(path);
            changed |= !keep && head.is_some();
            keep
        });
        let fresh = read_missing(&pending, &read);
        for ((i, path, stamp), head) in pending.into_iter().zip(fresh) {
            let previous = heads.insert(path, (stamp, head.clone()));
            changed |= head.is_some() || matches!(previous, Some((_, Some(_))));
            out[i] = head;
        }
        if changed {
            self.changed.store(true, Ordering::Relaxed);
        }
        out.into_iter().flatten().collect()
    }
}

// Bound concurrent JSON parsing and avoid creating threads on small refreshes.
fn read_missing<T: Send>(
    pending: &[(usize, PathBuf, FileStamp)],
    read: &(impl Fn(&Path) -> Option<T> + Sync),
) -> Vec<Option<T>> {
    let parse = |files: &[(usize, PathBuf, FileStamp)]| {
        files
            .iter()
            .map(|(_, path, _)| read(path))
            .collect::<Vec<_>>()
    };
    if pending.len() < 32 {
        return parse(pending);
    }
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    std::thread::scope(|scope| {
        let tasks: Vec<_> = pending
            .chunks(pending.len().div_ceil(workers))
            .map(|chunk| scope.spawn(move || parse(chunk)))
            .collect();
        tasks
            .into_iter()
            .flat_map(|task| task.join().expect("session head reader"))
            .collect()
    })
}

fn stamp(path: &Path) -> Option<FileStamp> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn parallel_reads_preserve_order_skip_empty_and_revalidate_restored_heads() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = (0..100)
            .map(|i| {
                let path = dir.path().join(i.to_string());
                fs::write(&path, i.to_string()).unwrap();
                path
            })
            .collect();
        let cache = HeadCache::new();
        let first = cache.read_all(paths.clone(), |path| {
            (path != paths[1]).then(|| path.to_owned())
        });
        assert_eq!(first, [&paths[..1], &paths[2..]].concat());
        let next = HeadCache::new();
        next.seed(cache.snapshot(), |path| path);
        fs::write(&paths[3], "changed").unwrap();
        fs::remove_file(&paths[0]).unwrap();
        let reads = AtomicUsize::new(0);
        let second = next.read_all(paths.clone(), |path| {
            assert!(path == paths[1] || path == paths[3]);
            reads.fetch_add(1, Ordering::Relaxed);
            Some(path.to_owned())
        });
        assert_eq!(reads.load(Ordering::Relaxed), 2);
        assert_eq!(second, paths[1..]);
    }

    #[test]
    fn rereads_only_files_that_changed_and_forgets_removed_ones() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.jsonl");
        let b = dir.path().join("b.jsonl");
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        let cache = HeadCache::new();
        let reads = AtomicUsize::new(0);
        let read = |path: &Path| {
            reads.fetch_add(1, Ordering::Relaxed);
            fs::read_to_string(path).ok()
        };

        let first = cache.read_all([a.clone(), b.clone()], read);
        let second = cache.read_all([a.clone(), b.clone()], read);
        assert_eq!(first, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(second, first, "unchanged files give the same heads");
        assert_eq!(
            reads.load(Ordering::Relaxed),
            2,
            "unchanged files are not read again"
        );

        fs::OpenOptions::new()
            .append(true)
            .open(&b)
            .unwrap()
            .write_all(b"b")
            .unwrap();
        let third = cache.read_all([a.clone(), b.clone()], read);
        assert_eq!(third, vec!["a".to_string(), "bb".to_string()]);
        assert_eq!(
            reads.load(Ordering::Relaxed),
            3,
            "only the grown file is read again"
        );

        cache.read_all([b.clone()], read);
        assert_eq!(
            cache.heads.lock().unwrap().len(),
            1,
            "a file no longer listed is forgotten"
        );
    }
}
