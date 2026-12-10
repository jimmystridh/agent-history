//! agent-history's own small JSON files (Stars, Labels), shared by every
//! frontend. Each change re-reads the file under a lock and replaces it
//! atomically, so what another frontend wrote meanwhile is kept.

use fs2::FileExt;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::fs::{self, OpenOptions};
use std::path::Path;

use crate::error::Result;

/// The file's contents; a missing or unreadable file reads as the default.
pub(crate) fn read<T: DeserializeOwned + Default>(file: &Path) -> T {
    fs::read_to_string(file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Applies `change` to the current contents and writes them back when it
/// returns `true`.
pub(crate) fn update<T, R>(
    file: &Path,
    change: impl FnOnce(&mut T) -> Result<(bool, R)>,
) -> Result<R>
where
    T: DeserializeOwned + Serialize + Default,
{
    let dir = file.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)?;
    let name = file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(format!("{name}.lock")))?;
    lock.lock_exclusive()?;
    let mut contents: T = read(file);
    let (changed, result) = change(&mut contents)?;
    if changed {
        let staged = dir.join(format!("{name}.tmp"));
        fs::write(&staged, serde_json::to_string_pretty(&contents)?)?;
        fs::rename(&staged, file)?;
    }
    Ok(result)
}
