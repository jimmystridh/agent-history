use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::harness::Harness;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    File,
    FactoryMission,
    OpenCode,
    /// A Claude Code session the Claude desktop app ran in its virtual
    /// machine (Cowork); read-only, since the app owns its files.
    Cowork,
    /// An ordinary Claude Code session that the Claude desktop app's Code tab
    /// also shows.
    ClaudeDesktop,
}

impl SessionKind {
    pub fn is_factory_mission(self) -> bool {
        matches!(self, Self::FactoryMission)
    }

    pub fn supports_resume(self) -> bool {
        !matches!(self, Self::FactoryMission | Self::Cowork)
    }

    /// Whether agent-history may change the Session's files.
    pub fn is_writable(self) -> bool {
        self != Self::Cowork
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SessionScope {
    Live,
    Archive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionLocator {
    ClaudeFile { id: String, file: PathBuf },
    CodexFile { id: String, file: PathBuf },
    FactorySession { id: String, file: PathBuf },
    FactoryMission { id: String, file: PathBuf },
    OpenCode { id: String, file: PathBuf },
    Antigravity { id: String, file: PathBuf },
}

impl SessionLocator {
    pub fn file_session(id: String, harness: Harness, file: PathBuf) -> Self {
        match harness {
            Harness::Claude => Self::ClaudeFile { id, file },
            Harness::Codex => Self::CodexFile { id, file },
            Harness::Droid => Self::FactorySession { id, file },
            Harness::Opencode => Self::OpenCode { id, file },
            Harness::Antigravity => Self::Antigravity { id, file },
        }
    }

    pub fn factory_mission(id: String, file: PathBuf) -> Self {
        Self::FactoryMission { id, file }
    }

    pub fn id(&self) -> &str {
        match self {
            Self::ClaudeFile { id, .. }
            | Self::CodexFile { id, .. }
            | Self::FactorySession { id, .. }
            | Self::FactoryMission { id, .. }
            | Self::OpenCode { id, .. }
            | Self::Antigravity { id, .. } => id,
        }
    }

    pub fn file(&self) -> &PathBuf {
        match self {
            Self::ClaudeFile { file, .. }
            | Self::CodexFile { file, .. }
            | Self::FactorySession { file, .. }
            | Self::FactoryMission { file, .. }
            | Self::OpenCode { file, .. }
            | Self::Antigravity { file, .. } => file,
        }
    }
}
