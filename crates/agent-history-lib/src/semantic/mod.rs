//! Semantic search: finds Sessions by meaning rather than exact words, with a
//! local embedding model the user opts into (ADR 0006).
//!
//! Nothing leaves the machine: the model is downloaded once, and every
//! Passage is embedded in-process. Whether semantic search is on is simply
//! whether the model is installed, so every frontend agrees without a setting.

pub mod embedder;
pub mod hybrid;
pub mod index;
pub mod model;
pub mod passages;
pub mod worker;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

#[cfg(feature = "semantic")]
pub use embedder::E5Embedder;
pub use embedder::Embedder;
#[cfg(any(test, feature = "fixtures"))]
pub use embedder::WordHashEmbedder;
pub use hybrid::{Meaning, SearchMode};
pub use index::{SemanticHit, SemanticIndex, SemanticStats};
pub use model::DownloadProgress;
pub use worker::{SemanticEvent, SemanticHandles, SemanticRequest, SemanticWorker, SharedEmbedder};

use crate::error::{HistoryError, Result};
use crate::unified::AgentHistory;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticStatus {
    /// This build has no embedding runtime for the platform.
    Unavailable,
    /// Available but not turned on: the model isn't downloaded.
    Off,
    On,
}

/// Where semantic search keeps its model and index, and how it is turned on
/// and off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticSearch {
    data_dir: PathBuf,
    stand_in: bool,
}

impl SemanticSearch {
    /// Whether this build can run the embedding model at all.
    pub const AVAILABLE: bool = cfg!(feature = "semantic");

    pub fn new(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            stand_in: false,
        }
    }

    pub fn for_history(history: &AgentHistory) -> Self {
        Self::new(history.data_dir())
    }

    /// Semantic search that is always on and uses a word-hashing stand-in for
    /// the model, for tests and demo data.
    #[cfg(any(test, feature = "fixtures"))]
    pub fn with_stand_in_model(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            stand_in: true,
        }
    }

    pub fn status(&self) -> SemanticStatus {
        if self.stand_in || (Self::AVAILABLE && model::is_installed(&self.model_dir())) {
            SemanticStatus::On
        } else if Self::AVAILABLE {
            SemanticStatus::Off
        } else {
            SemanticStatus::Unavailable
        }
    }

    pub fn is_on(&self) -> bool {
        self.status() == SemanticStatus::On
    }

    /// Bytes the model download takes.
    pub fn download_bytes() -> u64 {
        model::download_bytes()
    }

    pub fn model_dir(&self) -> PathBuf {
        model::model_dir(&self.data_dir)
    }

    pub fn index_path(&self) -> PathBuf {
        SemanticIndex::path_for(&self.data_dir)
    }

    /// Turns semantic search on by downloading the model. Sessions are
    /// embedded afterwards, by whichever frontend syncs next.
    pub fn install(
        &self,
        progress: impl FnMut(DownloadProgress),
        cancel: &AtomicBool,
    ) -> Result<()> {
        if self.stand_in {
            return Ok(());
        }
        #[cfg(feature = "semantic")]
        {
            model::install(&self.model_dir(), progress, cancel)
        }
        #[cfg(not(feature = "semantic"))]
        {
            let _ = (progress, cancel);
            Err(unavailable())
        }
    }

    /// Turns semantic search off and frees its disk space: deletes the model
    /// and the semantic index. Close any open [`SemanticIndex`] first.
    pub fn remove(&self) -> Result<()> {
        model::remove(&self.model_dir())?;
        let index = self.index_path();
        for suffix in ["", "-wal", "-shm", ".sync-lock"] {
            let path = PathBuf::from(format!("{}{suffix}", index.display()));
            match fs::remove_file(&path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(error.into())
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Disk space the model and index take.
    pub fn disk_bytes(&self) -> u64 {
        let model: u64 = fs::read_dir(self.model_dir())
            .map(|entries| {
                entries
                    .flatten()
                    .filter_map(|entry| entry.metadata().ok())
                    .map(|metadata| metadata.len())
                    .sum()
            })
            .unwrap_or(0);
        let index: u64 = ["", "-wal"]
            .iter()
            .filter_map(|suffix| {
                fs::metadata(format!("{}{suffix}", self.index_path().display())).ok()
            })
            .map(|metadata| metadata.len())
            .sum();
        model + index
    }

    pub fn open_index(&self) -> Result<SemanticIndex> {
        SemanticIndex::open(&self.index_path())
    }

    /// Loads the model, which takes a second or two.
    pub fn load_embedder(&self) -> Result<Box<dyn Embedder>> {
        #[cfg(any(test, feature = "fixtures"))]
        if self.stand_in {
            return Ok(Box::new(WordHashEmbedder));
        }
        if !self.is_on() {
            return Err(HistoryError::Semantic("semantic search is off".into()));
        }
        #[cfg(feature = "semantic")]
        {
            Ok(Box::new(E5Embedder::load(
                &self.model_dir(),
                embedding_threads(),
            )?))
        }
        #[cfg(not(feature = "semantic"))]
        {
            Err(unavailable())
        }
    }
}

/// Cores the model may use: half of them, which is nearly as fast as all
/// and leaves the machine responsive during a first build.
#[cfg(feature = "semantic")]
fn embedding_threads() -> usize {
    std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).max(1))
}

#[cfg(not(feature = "semantic"))]
fn unavailable() -> HistoryError {
    HistoryError::Semantic("this build of agent-history can't run the embedding model".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_deletes_the_model_and_the_index_files() {
        let data = tempfile::tempdir().unwrap();
        let semantic = SemanticSearch::new(data.path());
        fs::create_dir_all(semantic.model_dir()).unwrap();
        fs::write(semantic.model_dir().join("config.json"), "{}").unwrap();
        drop(semantic.open_index().unwrap());
        assert!(semantic.disk_bytes() > 0);

        semantic.remove().unwrap();

        assert!(!semantic.model_dir().exists());
        assert!(!semantic.index_path().exists());
        assert_eq!(semantic.disk_bytes(), 0);
        assert_ne!(semantic.status(), SemanticStatus::On);
    }

    #[test]
    fn the_stand_in_is_always_on_and_never_downloads() {
        let data = tempfile::tempdir().unwrap();
        let semantic = SemanticSearch::with_stand_in_model(data.path());

        assert_eq!(semantic.status(), SemanticStatus::On);
        semantic.install(|_| {}, &AtomicBool::new(false)).unwrap();
        assert!(!semantic.model_dir().exists());
        assert_eq!(semantic.load_embedder().unwrap().model_id(), "word-hash");
    }
}
