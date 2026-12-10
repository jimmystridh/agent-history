//! The embedding model's files: where they live, how big they are, and how
//! they are fetched and checked.
//!
//! The model is multilingual-e5-small, int8-quantized ONNX, pinned to one
//! Hugging Face revision. Every file is checked against its SHA-256 before it
//! is used, so a changed upload can't slip in.

use std::fs;
use std::path::{Path, PathBuf};
#[cfg(feature = "semantic")]
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(feature = "semantic")]
use crate::error::HistoryError;
use crate::error::Result;

/// Names the model and its revision; stored with every vector so a model
/// change re-embeds everything.
pub const MODEL_ID: &str = "multilingual-e5-small-int8@761b726";
#[cfg(feature = "semantic")]
const REPOSITORY: &str = "Xenova/multilingual-e5-small";
#[cfg(feature = "semantic")]
const REVISION: &str = "761b726dd34fb83930e26aab4e9ac3899aa1fa78";
const DIRECTORY: &str = "multilingual-e5-small";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelFile {
    pub name: &'static str,
    remote_path: &'static str,
    pub bytes: u64,
    sha256: &'static str,
}

pub const FILES: [ModelFile; 5] = [
    ModelFile {
        name: "model_quantized.onnx",
        remote_path: "onnx/model_quantized.onnx",
        bytes: 118_308_185,
        sha256: "f80102d3f2a1229f387d3c81909990d8945513e347b0eab049f7de3c6f98c193",
    },
    ModelFile {
        name: "tokenizer.json",
        remote_path: "tokenizer.json",
        bytes: 17_082_730,
        sha256: "0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39",
    },
    ModelFile {
        name: "config.json",
        remote_path: "config.json",
        bytes: 658,
        sha256: "cb99455288675345e1a4f411438d5d0adbba5fbd3a67ea4fb03c015433b996c1",
    },
    ModelFile {
        name: "special_tokens_map.json",
        remote_path: "special_tokens_map.json",
        bytes: 167,
        sha256: "d05497f1da52c5e09554c0cd874037a083e1dc1b9cfd48034d1c717f1afc07a7",
    },
    ModelFile {
        name: "tokenizer_config.json",
        remote_path: "tokenizer_config.json",
        bytes: 443,
        sha256: "a1d6bc8734a6f635dc158508bef000f8e2e5a759c7d92f984b2c86e5ff53425b",
    },
];

/// Bytes fetched by [`install`].
pub fn download_bytes() -> u64 {
    FILES.iter().map(|file| file.bytes).sum()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DownloadProgress {
    pub done: u64,
    pub total: u64,
}

/// The model directory under agent-history's data directory.
pub fn model_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models").join(DIRECTORY)
}

/// Whether every file is present at its expected size. Hashes are checked
/// when the files are downloaded, not on every start.
pub fn is_installed(dir: &Path) -> bool {
    FILES.iter().all(|file| {
        fs::metadata(dir.join(file.name)).is_ok_and(|metadata| metadata.len() == file.bytes)
    })
}

/// Deletes the model directory, if there is one.
pub fn remove(dir: &Path) -> Result<()> {
    match fs::remove_dir_all(dir) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

/// Downloads every missing file into `dir`, checking each against its
/// SHA-256. Files land under a temporary name and are renamed only once
/// verified, so an interrupted download never looks installed.
#[cfg(feature = "semantic")]
pub fn install(
    dir: &Path,
    mut progress: impl FnMut(DownloadProgress),
    cancel: &AtomicBool,
) -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};

    fs::create_dir_all(dir)?;
    let total = download_bytes();
    let mut done = 0;
    progress(DownloadProgress { done, total });
    for file in FILES {
        let target = dir.join(file.name);
        if fs::metadata(&target).is_ok_and(|metadata| metadata.len() == file.bytes) {
            done += file.bytes;
            progress(DownloadProgress { done, total });
            continue;
        }
        let url = format!(
            "https://huggingface.co/{REPOSITORY}/resolve/{REVISION}/{}",
            file.remote_path
        );
        let response = ureq::get(&url).call().map_err(|error| {
            HistoryError::Semantic(format!("couldn't download {}: {error}", file.name))
        })?;
        let staged = dir.join(format!("{}.part", file.name));
        let mut writer = fs::File::create(&staged)?;
        let mut reader = response.into_reader();
        let mut hasher = Sha256::new();
        let mut buffer = vec![0; 256 * 1024];
        let mut received = 0;
        loop {
            if cancel.load(Ordering::Relaxed) {
                drop(writer);
                let _ = fs::remove_file(&staged);
                return Err(HistoryError::Cancelled);
            }
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            writer.write_all(&buffer[..read])?;
            hasher.update(&buffer[..read]);
            received += read as u64;
            progress(DownloadProgress {
                done: done + received.min(file.bytes),
                total,
            });
        }
        writer.sync_all()?;
        drop(writer);
        let digest: String = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if received != file.bytes || digest != file.sha256 {
            let _ = fs::remove_file(&staged);
            return Err(HistoryError::Semantic(format!(
                "{} didn't match its expected checksum; try again",
                file.name
            )));
        }
        fs::rename(&staged, &target)?;
        done += file.bytes;
        progress(DownloadProgress { done, total });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_means_every_file_at_its_expected_size() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_installed(dir.path()));

        for file in FILES {
            let handle = fs::File::create(dir.path().join(file.name)).unwrap();
            handle.set_len(file.bytes).unwrap();
        }
        assert!(is_installed(dir.path()));

        fs::File::create(dir.path().join("tokenizer.json"))
            .unwrap()
            .set_len(10)
            .unwrap();
        assert!(
            !is_installed(dir.path()),
            "a truncated file isn't installed"
        );
    }

    #[test]
    fn remove_deletes_the_directory_and_tolerates_absence() {
        let data = tempfile::tempdir().unwrap();
        let dir = model_dir(data.path());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.json"), "{}").unwrap();

        remove(&dir).unwrap();
        assert!(!dir.exists());
        remove(&dir).unwrap();
    }

    #[test]
    fn the_download_is_about_135_megabytes() {
        assert_eq!(download_bytes() / 1_000_000, 135);
    }
}
