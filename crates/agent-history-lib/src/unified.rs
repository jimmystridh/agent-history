//! Unified reader aggregating session history across all supported harnesses.

use std::path::{Path, PathBuf};

use crate::codex::CodexReader;
use crate::error::{HistoryError, Result};
use crate::factory::FactoryReader;
use crate::harness::Harness;
use crate::opencode::OpenCodeReader;
use crate::paths::archive_root_dir;
use crate::reader::{ChatReader, ConversationMeta};
use crate::session::{SessionKind, SessionLocator, SessionScope};
use crate::transcript::Transcript;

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
        self.list_sessions_in_scope(SessionScope::Live, filter)
    }

    /// List sessions from a concrete source scope.
    ///
    /// Archive scope currently contains Claude Code archives only, because the
    /// other supported harnesses do not expose archive files under this app's
    /// archive directory.
    pub fn list_sessions_in_scope(
        &self,
        scope: SessionScope,
        filter: Option<Harness>,
    ) -> Vec<ConversationMeta> {
        match scope {
            SessionScope::Live => self.list_live_sessions(filter),
            SessionScope::Archive => self.list_archived_sessions(filter),
        }
    }

    fn list_live_sessions(&self, filter: Option<Harness>) -> Vec<ConversationMeta> {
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

    pub fn list_archived_sessions(&self, filter: Option<Harness>) -> Vec<ConversationMeta> {
        if filter.is_some_and(|h| h != Harness::Claude) {
            return Vec::new();
        }

        let archive_dir = archive_root_dir(self.claude.projects_dir());
        if !archive_dir.exists() {
            return Vec::new();
        }

        ChatReader::with_projects_dir(archive_dir)
            .list_conversations()
            .unwrap_or_default()
    }

    /// Fetch the full Transcript for a session.
    pub fn get_transcript_for(&self, locator: &SessionLocator) -> Result<Transcript> {
        Ok(self.get_meta_and_transcript(locator)?.1)
    }

    /// Fetch the full transcript along with refreshed metadata.
    pub fn get_meta_and_transcript(
        &self,
        locator: &SessionLocator,
    ) -> Result<(ConversationMeta, Transcript)> {
        match locator {
            SessionLocator::ClaudeFile { file, .. } => ChatReader::parse_conversation_file(file),
            SessionLocator::CodexFile { file, .. } => CodexReader::parse_file(file),
            SessionLocator::FactorySession { file, .. } => FactoryReader::parse_session_file(file),
            SessionLocator::FactoryMission { file, .. } => FactoryReader::parse_mission(file),
            SessionLocator::OpenCode { id, .. } => self.opencode.get_transcript_by_id(id),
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
            Harness::Droid if meta.kind == SessionKind::FactoryMission => meta.created_at,
            Harness::Droid => ChatReader::latest_message_time_ms(&meta.file),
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

    pub fn find_claude_by_id(&self, id: &str, include_archived: bool) -> Option<ConversationMeta> {
        self.list_sessions(Some(Harness::Claude))
            .into_iter()
            .find(|meta| meta.id == id)
            .or_else(|| {
                include_archived
                    .then(|| self.find_archived_by_id(id))
                    .flatten()
            })
    }

    pub fn find_archived_by_id(&self, id: &str) -> Option<ConversationMeta> {
        self.list_archived_sessions(Some(Harness::Claude))
            .into_iter()
            .find(|meta| meta.id == id)
    }

    /// Resolve an archived Claude session file under the projects-archive dir.
    pub fn claude_archive_file(&self, id: &str) -> Option<PathBuf> {
        self.find_archived_by_id(id).map(|meta| meta.file)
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
