//! What listing reads from the head of each session file, kept per file so
//! relisting a large history only parses the files written since.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// A file's modification time and length; its head is re-read when either
/// changes.
type FileStamp = (SystemTime, u64);

pub(crate) struct HeadCache<T> {
    heads: Mutex<HashMap<PathBuf, (FileStamp, Option<T>)>>,
}

impl<T: Clone> HeadCache<T> {
    pub(crate) fn new() -> Self {
        Self {
            heads: Mutex::new(HashMap::new()),
        }
    }

    /// The heads of `files` in order, skipping files `read` finds nothing
    /// in. Unchanged files reuse their cached head; files no longer listed
    /// are forgotten.
    pub(crate) fn read_all(
        &self,
        files: impl IntoIterator<Item = PathBuf>,
        read: impl Fn(&Path) -> Option<T>,
    ) -> Vec<T> {
        let mut heads = self.heads.lock().unwrap_or_else(|e| e.into_inner());
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for path in files {
            let Some(stamp) = stamp(&path) else {
                continue;
            };
            let head = match heads.get(&path) {
                Some((cached, head)) if *cached == stamp => head.clone(),
                _ => {
                    let head = read(&path);
                    heads.insert(path.clone(), (stamp, head.clone()));
                    head
                }
            };
            seen.insert(path);
            out.extend(head);
        }
        heads.retain(|path, _| seen.contains(path));
        out
    }
}

fn stamp(path: &Path) -> Option<FileStamp> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::io::Write;

    use super::*;

    #[test]
    fn rereads_only_files_that_changed_and_forgets_removed_ones() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.jsonl");
        let b = dir.path().join("b.jsonl");
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        let cache = HeadCache::new();
        let reads = Cell::new(0);
        let read = |path: &Path| {
            reads.set(reads.get() + 1);
            fs::read_to_string(path).ok()
        };

        let first = cache.read_all([a.clone(), b.clone()], read);
        let second = cache.read_all([a.clone(), b.clone()], read);
        assert_eq!(first, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(second, first, "unchanged files give the same heads");
        assert_eq!(reads.get(), 2, "unchanged files are not read again");

        fs::OpenOptions::new()
            .append(true)
            .open(&b)
            .unwrap()
            .write_all(b"b")
            .unwrap();
        let third = cache.read_all([a.clone(), b.clone()], read);
        assert_eq!(third, vec!["a".to_string(), "bb".to_string()]);
        assert_eq!(reads.get(), 3, "only the grown file is read again");

        cache.read_all([b.clone()], read);
        assert_eq!(
            cache.heads.lock().unwrap().len(),
            1,
            "a file no longer listed is forgotten"
        );
    }
}
