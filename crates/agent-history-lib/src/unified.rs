//! Unified reader aggregating session history across all supported harnesses.

use std::path::{Path, PathBuf};

use crate::codex::CodexReader;
use crate::error::{HistoryError, Result};
use crate::factory::FactoryReader;
use crate::harness::Harness;
use crate::opencode::OpenCodeReader;
use crate::reader::{ChatReader, ConversationMeta, Message};

/// Aggregates session history from Claude Code, Codex, Droid, and OpenCode.
pub struct AgentHistory {
    claude: ChatReader,
    codex: CodexReader,
    factory: FactoryReader,
    opencode: OpenCodeReader,
}

impl AgentHistory {
    /// Discover all harnesses at their default home-directory locations.
    pub fn new() -> Self {
        Self {
            claude: ChatReader::new(),
            codex: CodexReader::new(),
            factory: FactoryReader::new(),
            opencode: OpenCodeReader::new(),
        }
    }

    /// Like `new()` but points the Claude Code reader at an explicit projects
    /// directory (used by `--projects-dir` / `--demo`).
    pub fn with_claude_projects_dir(claude_dir: PathBuf) -> Self {
        Self {
            claude: ChatReader::with_projects_dir(claude_dir),
            codex: CodexReader::new(),
            factory: FactoryReader::new(),
            opencode: OpenCodeReader::new(),
        }
    }

    /// Access the Claude Code reader (used for archive/rename/repath operations).
    pub fn claude_reader(&self) -> &ChatReader {
        &self.claude
    }

    /// The Claude Code projects directory (`~/.claude/projects`).
    pub fn claude_projects_dir(&self) -> &Path {
        self.claude.projects_dir()
    }

    pub fn codex_reader(&self) -> &CodexReader {
        &self.codex
    }

    pub fn factory_reader(&self) -> &FactoryReader {
        &self.factory
    }

    pub fn opencode_reader(&self) -> &OpenCodeReader {
        &self.opencode
    }

    /// List sessions from all harnesses, optionally filtered to one harness.
    pub fn list_sessions(&self, filter: Option<Harness>) -> Vec<ConversationMeta> {
        let mut out = Vec::new();
        let want = |h: Harness| filter.is_none_or(|f| f == h);

        if want(Harness::Claude) {
            if let Ok(list) = self.claude.list_conversations() {
                out.extend(list);
            }
        }
        if want(Harness::Codex) {
            if let Ok(list) = self.codex.list_sessions() {
                out.extend(list);
            }
        }
        if want(Harness::Droid) {
            if let Ok(list) = self.factory.list_all() {
                out.extend(list);
            }
        }
        if want(Harness::Opencode) {
            if let Ok(list) = self.opencode.list_sessions() {
                out.extend(list);
            }
        }
        out
    }

    /// Fetch the full message transcript for a session.
    pub fn get_messages_for(
        &self,
        harness: Harness,
        is_mission: bool,
        id: &str,
        file_path: &Path,
    ) -> Result<Vec<Message>> {
        match harness {
            Harness::Claude => Ok(ChatReader::parse_conversation_file(file_path)?.1),
            Harness::Codex => Ok(CodexReader::parse_file(file_path)?.1),
            Harness::Droid => {
                if is_mission {
                    Ok(FactoryReader::parse_mission(file_path)?.1)
                } else {
                    Ok(FactoryReader::parse_session_file(file_path)?.1)
                }
            }
            Harness::Opencode => Ok(self.opencode.get_messages_by_id(id)?.1),
        }
    }

    /// Fetch the full transcript along with refreshed metadata.
    pub fn get_meta_and_messages(
        &self,
        harness: Harness,
        is_mission: bool,
        id: &str,
        file_path: &Path,
    ) -> Result<(ConversationMeta, Vec<Message>)> {
        match harness {
            Harness::Claude => ChatReader::parse_conversation_file(file_path),
            Harness::Codex => CodexReader::parse_file(file_path),
            Harness::Droid => {
                if is_mission {
                    FactoryReader::parse_mission(file_path)
                } else {
                    FactoryReader::parse_session_file(file_path)
                }
            }
            Harness::Opencode => self.opencode.get_messages_by_id(id),
        }
    }

    /// Best-effort last message time for a session.
    /// For JSONL harnesses this scans the file; for OpenCode/missions it uses
    /// the pre-computed `updated_at` from the metadata.
    pub fn latest_message_time_ms(meta: &ConversationMeta) -> Option<i64> {
        if let Some(u) = meta.updated_at {
            return Some(u);
        }
        match meta.harness {
            Harness::Claude | Harness::Codex => ChatReader::latest_message_time_ms(&meta.file),
            Harness::Droid => {
                if meta.is_mission {
                    meta.created_at
                } else {
                    ChatReader::latest_message_time_ms(&meta.file)
                }
            }
            Harness::Opencode => meta.created_at,
        }
    }

    /// Look up a session across all harnesses by id (first match wins).
    pub fn find_by_id(&self, id: &str) -> Option<ConversationMeta> {
        for h in Harness::all() {
            for meta in self.list_sessions(Some(*h)) {
                if meta.id == id {
                    return Some(meta);
                }
            }
        }
        None
    }

    /// Resolve an archived Claude session file under the projects-archive dir.
    pub fn claude_archive_file(&self, id: &str) -> Option<PathBuf> {
        let archive_dir = crate::paths::archive_root_dir(self.claude.projects_dir());
        if !archive_dir.exists() {
            return None;
        }
        let reader = ChatReader::with_projects_dir(archive_dir);
        reader
            .list_conversations()
            .ok()?
            .into_iter()
            .find(|c| c.id == id)
            .map(|c| c.file)
    }
}

impl Default for AgentHistory {
    fn default() -> Self {
        Self::new()
    }
}

/// Error-tolerant variant used when a harness lookup should not propagate.
pub fn lookup_or_not_found(meta: Option<ConversationMeta>, id: &str) -> Result<ConversationMeta> {
    meta.ok_or_else(|| HistoryError::SessionNotFound(PathBuf::from(id)))
}
