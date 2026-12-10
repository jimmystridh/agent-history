//! Stars: the user's own marks on Sessions, kept by agent-history for every
//! Harness in `<data dir>/stars.json` and never written into a Harness's
//! storage. A Star belongs to a Session's Harness and id, so it outlives
//! renames, moves and archiving; entries for Sessions that are gone stay and
//! simply match nothing, so a Session that comes back keeps its Star.

use chrono::Utc;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::harness::Harness;

pub const STARS_FILE: &str = "stars.json";

pub struct Stars {
    file: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StarsFile {
    #[serde(default)]
    stars: Vec<Starred>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Starred {
    harness: Harness,
    id: String,
    starred_at_ms: i64,
}

impl Stars {
    pub fn at(file: PathBuf) -> Self {
        Self { file }
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    /// The starred Sessions; an unreadable file reads as none.
    pub fn read(&self) -> HashSet<(Harness, String)> {
        self.load()
            .stars
            .into_iter()
            .map(|star| (star.harness, star.id))
            .collect()
    }

    pub fn is_starred(&self, harness: Harness, id: &str) -> bool {
        self.load()
            .stars
            .iter()
            .any(|star| star.harness == harness && star.id == id)
    }

    /// Stars or unstars a Session. Re-reads the file under a lock first, so
    /// Stars set meanwhile by another frontend are kept.
    pub fn set(&self, harness: Harness, id: &str, starred: bool) -> Result<()> {
        let dir = self.file.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(dir)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(format!("{STARS_FILE}.lock")))?;
        lock.lock_exclusive()?;
        let mut file = self.load();
        let present = file
            .stars
            .iter()
            .any(|star| star.harness == harness && star.id == id);
        match (starred, present) {
            (true, false) => file.stars.push(Starred {
                harness,
                id: id.to_string(),
                starred_at_ms: Utc::now().timestamp_millis(),
            }),
            (false, true) => file
                .stars
                .retain(|star| !(star.harness == harness && star.id == id)),
            _ => return Ok(()),
        }
        let staged = self.file.with_extension("json.tmp");
        fs::write(&staged, serde_json::to_string_pretty(&file)?)?;
        fs::rename(&staged, &self.file)?;
        Ok(())
    }

    fn load(&self) -> StarsFile {
        fs::read_to_string(&self.file)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn stars(dir: &TempDir) -> Stars {
        Stars::at(dir.path().join("data").join(STARS_FILE))
    }

    #[test]
    fn starring_and_unstarring_round_trips() {
        let dir = TempDir::new().unwrap();
        let stars = stars(&dir);
        assert!(stars.read().is_empty(), "no file reads as no Stars");

        stars.set(Harness::Codex, "a", true).unwrap();
        stars.set(Harness::Claude, "a", true).unwrap();
        stars.set(Harness::Codex, "a", true).unwrap();
        assert_eq!(stars.read().len(), 2, "Harness and id together name a Star");
        assert!(stars.is_starred(Harness::Codex, "a"));

        stars.set(Harness::Codex, "a", false).unwrap();
        assert!(!stars.is_starred(Harness::Codex, "a"));
        assert!(stars.is_starred(Harness::Claude, "a"), "others untouched");
    }

    #[test]
    fn keeps_stars_another_frontend_wrote_meanwhile() {
        let dir = TempDir::new().unwrap();
        let desktop = stars(&dir);
        let tui = stars(&dir);
        desktop.set(Harness::Codex, "from-desktop", true).unwrap();
        tui.set(Harness::Droid, "from-tui", true).unwrap();
        assert_eq!(
            desktop.read(),
            HashSet::from([
                (Harness::Codex, "from-desktop".to_string()),
                (Harness::Droid, "from-tui".to_string()),
            ])
        );
    }

    #[test]
    fn unreadable_file_reads_as_none_and_is_replaced_on_write() {
        let dir = TempDir::new().unwrap();
        let stars = stars(&dir);
        fs::create_dir_all(stars.file().parent().unwrap()).unwrap();
        fs::write(stars.file(), "not json").unwrap();
        assert!(stars.read().is_empty());
        stars.set(Harness::Opencode, "x", true).unwrap();
        assert!(stars.is_starred(Harness::Opencode, "x"));
    }
}
