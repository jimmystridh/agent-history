use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::replace::write_like;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionIndexEntry {
    pub session_id: String,
    pub full_path: String,
    #[serde(default)]
    pub file_mtime: Option<i64>,
    #[serde(default)]
    pub first_prompt: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub custom_title: Option<String>,
    #[serde(default)]
    pub message_count: Option<u32>,
    #[serde(default)]
    pub created: Option<String>,
    #[serde(default)]
    pub modified: Option<String>,
    #[serde(default)]
    pub git_branch: Option<String>,
    #[serde(default)]
    pub project_path: Option<String>,
    #[serde(default)]
    pub is_sidechain: Option<bool>,
    /// What Claude Code writes that agent-history does not know.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionIndex {
    pub version: u32,
    pub entries: Vec<SessionIndexEntry>,
    #[serde(default)]
    pub original_path: Option<String>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl SessionIndex {
    pub fn load(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let reader = BufReader::new(file);
        let index: SessionIndex = serde_json::from_reader(reader)?;
        Ok(index)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        write_like(path, path, |out| {
            Ok(serde_json::to_writer_pretty(out, self)?)
        })
    }

    pub fn find_entry(&self, session_id: &str) -> Option<&SessionIndexEntry> {
        self.entries.iter().find(|e| e.session_id == session_id)
    }

    pub fn find_entry_mut(&mut self, session_id: &str) -> Option<&mut SessionIndexEntry> {
        self.entries.iter_mut().find(|e| e.session_id == session_id)
    }
}

pub struct SessionIndexCache {
    indexes: HashMap<PathBuf, SessionIndex>,
}

impl SessionIndexCache {
    pub fn new() -> Self {
        Self {
            indexes: HashMap::new(),
        }
    }

    pub fn load_for_project(&mut self, project_dir: &Path) -> Option<&SessionIndex> {
        let index_path = project_dir.join("sessions-index.json");
        if !index_path.exists() {
            return None;
        }

        if !self.indexes.contains_key(project_dir) {
            if let Ok(index) = SessionIndex::load(&index_path) {
                self.indexes.insert(project_dir.to_path_buf(), index);
            }
        }

        self.indexes.get(project_dir)
    }

    pub fn find_entry_for_session(&mut self, session_file: &Path) -> Option<SessionIndexEntry> {
        let project_dir = session_file.parent()?;
        let session_id = session_file.file_stem()?.to_str()?;

        let index = self.load_for_project(project_dir)?;
        index.find_entry(session_id).cloned()
    }
}

impl Default for SessionIndexCache {
    fn default() -> Self {
        Self::new()
    }
}

pub fn update_custom_title(session_file: &Path, new_title: &str) -> Result<()> {
    let project_dir = session_file
        .parent()
        .ok_or_else(|| crate::error::HistoryError::InvalidPath(session_file.to_path_buf()))?;
    let session_id = session_file
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| crate::error::HistoryError::InvalidPath(session_file.to_path_buf()))?;

    let index_path = project_dir.join("sessions-index.json");

    if !index_path.exists() {
        return Ok(());
    }

    let mut index = SessionIndex::load(&index_path)?;

    if let Some(entry) = index.find_entry_mut(session_id) {
        entry.custom_title = Some(new_title.to_string());
    } else {
        index.entries.push(SessionIndexEntry {
            session_id: session_id.to_string(),
            full_path: session_file.to_string_lossy().to_string(),
            custom_title: Some(new_title.to_string()),
            file_mtime: None,
            first_prompt: None,
            summary: None,
            message_count: None,
            created: None,
            modified: None,
            git_branch: None,
            project_path: None,
            is_sidechain: None,
            other: Map::new(),
        });
    }

    index.save(&index_path)?;
    Ok(())
}

pub fn index_path_for_session(session_file: &Path) -> Option<PathBuf> {
    session_file.parent().map(|p| p.join("sessions-index.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_a_title_keeps_fields_agent_history_does_not_know() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sessions-index.json");
        let written = serde_json::json!({
            "version": 1, "future": {"a": [1, 2]},
            "entries": [{"sessionId": "s", "fullPath": "/p/s.jsonl", "teamName": "blue"}]
        });
        std::fs::write(&path, written.to_string()).unwrap();

        update_custom_title(&dir.path().join("s.jsonl"), "New").unwrap();

        let read: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(read["future"], written["future"]);
        assert_eq!(read["entries"][0]["teamName"], "blue");
        assert_eq!(read["entries"][0]["customTitle"], "New");
    }
}
