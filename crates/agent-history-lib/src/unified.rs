//! Unified reader aggregating session history across all supported harnesses.

use std::path::{Path, PathBuf};

use crate::antigravity::AntigravityReader;
use crate::claude_desktop::ClaudeDesktop;
use crate::codex::CodexReader;
use crate::codex_store::CodexHome;
use crate::error::{HistoryError, Result};
use crate::factory::{FactoryReader, SessionHead};
use crate::harness::Harness;
use crate::head_cache::FileStamp;
use crate::opencode::OpenCodeReader;
use crate::paths::archive_root_dir;
use crate::reader::{ChatReader, ConversationMeta};
use crate::session::{SessionKind, SessionLocator, SessionScope};
use crate::transcript::{ChildRef, Transcript};

/// Where each Harness keeps its history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRoots {
    pub claude_projects: PathBuf,
    pub codex_home: PathBuf,
    pub factory_home: PathBuf,
    pub opencode_db: PathBuf,
    /// `~/.gemini`, home of the Antigravity IDE and CLI.
    pub gemini_home: PathBuf,
    /// The Claude desktop app's folder, which keeps its Cowork sessions and
    /// the titles of its Code-tab sessions.
    pub claude_desktop: PathBuf,
    /// agent-history's own data: search index, backups.
    pub data_dir: PathBuf,
}

impl HistoryRoots {
    pub fn discover() -> Self {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from(""));
        Self {
            claude_projects: crate::paths::harness_home("CLAUDE_CONFIG_DIR", ".claude")
                .join("projects"),
            codex_home: CodexHome::discover().root().to_owned(),
            data_dir: crate::paths::data_dir(),
            claude_desktop: dirs::config_dir()
                .map(|config| config.join("Claude"))
                .unwrap_or_else(|| Self::desktop_under(&home)),
            ..Self::under_home(&home)
        }
    }

    /// The default layout below an arbitrary home directory (fixtures, tests).
    pub fn under_home(home: &Path) -> Self {
        Self {
            claude_projects: home.join(".claude").join("projects"),
            codex_home: home.join(".codex"),
            factory_home: home.join(".factory"),
            opencode_db: home
                .join(".local")
                .join("share")
                .join("opencode")
                .join("opencode.db"),
            gemini_home: home.join(".gemini"),
            claude_desktop: Self::desktop_under(home),
            data_dir: home.join(".local").join("share").join("agent-history"),
        }
    }
}

impl HistoryRoots {
    fn desktop_under(home: &Path) -> PathBuf {
        home.join("Library")
            .join("Application Support")
            .join("Claude")
    }
}

/// Positive file lookups only. Preserve Droid parent links so that a restored
/// listing can still discover orphaned children and hide rejoined ones.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ListingHeads {
    claude: Vec<(FileStamp, ConversationMeta)>,
    droid: Vec<(FileStamp, SessionHead)>,
}

/// Aggregates session history from Claude Code, Codex, Droid, OpenCode and
/// Antigravity.
pub struct AgentHistory {
    claude: ChatReader,
    codex: CodexReader,
    factory: FactoryReader,
    opencode: OpenCodeReader,
    antigravity: AntigravityReader,
    claude_desktop: ClaudeDesktop,
    data_dir: PathBuf,
}

impl AgentHistory {
    /// Discover all harnesses at their default home-directory locations.
    pub fn new() -> Self {
        Self::with_roots(HistoryRoots::discover())
    }

    pub fn with_roots(roots: HistoryRoots) -> Self {
        Self {
            claude: ChatReader::with_projects_dir(roots.claude_projects),
            codex: CodexReader::with_home(CodexHome::at(roots.codex_home)),
            factory: FactoryReader::with_root(roots.factory_home),
            opencode: OpenCodeReader::with_db(roots.opencode_db),
            antigravity: AntigravityReader::with_home(roots.gemini_home),
            claude_desktop: ClaudeDesktop::at(roots.claude_desktop),
            data_dir: roots.data_dir,
        }
    }

    /// Like `new()` but points the Claude Code reader at an explicit projects
    /// directory (used by `--projects-dir` / `--demo`).
    pub fn with_claude_projects_dir(claude_dir: PathBuf) -> Self {
        Self::with_roots(HistoryRoots {
            claude_projects: claude_dir,
            ..HistoryRoots::discover()
        })
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// The user's Labels, shared by every frontend.
    pub fn labels(&self) -> crate::labels::Labels {
        crate::labels::Labels::at(self.data_dir.join(crate::labels::LABELS_FILE))
    }

    /// The user's Stars, shared by every frontend.
    pub fn stars(&self) -> crate::stars::Stars {
        crate::stars::Stars::at(self.data_dir.join(crate::stars::STARS_FILE))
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

    pub fn antigravity_reader(&self) -> &AntigravityReader {
        &self.antigravity
    }

    pub fn claude_desktop(&self) -> &ClaudeDesktop {
        &self.claude_desktop
    }

    /// Includes changes to Child Sessions that have no sidebar preview.
    pub fn listing_heads_changed(&self) -> bool {
        self.claude.heads.changed() || self.factory.heads.changed()
    }

    /// Take a snapshot for the next desktop launch. Re-read unusually long
    /// titles and summaries from the source instead of storing or truncating them.
    pub fn listing_heads(&self) -> ListingHeads {
        fn bounded(meta: &ConversationMeta) -> bool {
            [&meta.summary, &meta.custom_title]
                .into_iter()
                .flatten()
                .all(|text| text.chars().nth(240).is_none())
        }
        let mut claude = self.claude.heads.snapshot();
        let mut droid = self.factory.heads.snapshot();
        claude.retain(|(_, meta)| bounded(meta));
        droid.retain(|(_, (meta, _))| bounded(meta));
        ListingHeads { claude, droid }
    }

    /// Seed the in-memory caches. Listing still checks each path, length and
    /// timestamp and reapplies current desktop titles and parent relationships.
    pub fn seed_listing_heads(&self, heads: ListingHeads) {
        self.claude.heads.seed(heads.claude, |meta| &meta.file);
        self.factory.heads.seed(heads.droid, |(meta, _)| &meta.file);
    }

    /// List sessions from all harnesses, optionally filtered to one harness.
    pub fn list_sessions(&self, filter: Option<Harness>) -> Vec<ConversationMeta> {
        self.list_sessions_in_scope(SessionScope::Live, filter)
    }

    /// List sessions from a concrete source scope. Claude Code, Codex and
    /// Antigravity have an archive.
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
            if let Ok(mut list) = self.claude.list_conversations() {
                let mut desktop = self.claude_desktop.code_sessions();
                for meta in &mut list {
                    if let Some(title) = desktop.remove(&meta.id) {
                        ClaudeDesktop::apply_code_session(meta, title);
                    }
                }
                out.extend(list);
            }
            out.extend(self.claude_desktop.cowork_sessions(false));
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
        if want(Harness::Antigravity) {
            if let Ok(list) = self.antigravity.list_sessions() {
                out.extend(list);
            }
        }
        out
    }

    pub fn list_archived_sessions(&self, filter: Option<Harness>) -> Vec<ConversationMeta> {
        let want = |h: Harness| filter.is_none_or(|f| f == h);
        let mut out = Vec::new();
        if want(Harness::Claude) {
            let archive_dir = archive_root_dir(self.claude.projects_dir());
            if archive_dir.exists() {
                out.extend(
                    ChatReader::with_projects_dir(archive_dir)
                        .list_conversations()
                        .unwrap_or_default(),
                );
            }
            out.extend(self.claude_desktop.cowork_sessions(true));
        }
        if want(Harness::Codex) {
            out.extend(self.codex.list_archived().unwrap_or_default());
        }
        if want(Harness::Antigravity) {
            out.extend(self.antigravity.list_archived().unwrap_or_default());
        }
        out
    }

    /// Where a Child Session linked from `parent`'s Transcript lives.
    pub fn child_locator(
        &self,
        parent: &ConversationMeta,
        child: &ChildRef,
    ) -> Option<SessionLocator> {
        match parent.harness {
            Harness::Claude | Harness::Droid | Harness::Antigravity => child
                .file
                .clone()
                .map(|file| SessionLocator::file_session(child.id.clone(), parent.harness, file)),
            Harness::Codex => {
                self.codex
                    .find_file_by_id(&child.id)
                    .map(|file| SessionLocator::CodexFile {
                        id: child.id.clone(),
                        file,
                    })
            }
            Harness::Opencode => Some(SessionLocator::OpenCode {
                id: child.id.clone(),
                file: self.opencode.db_path().to_path_buf(),
            }),
        }
    }

    /// Fetch the full Transcript for a session.
    pub fn get_transcript_for(&self, locator: &SessionLocator) -> Result<Transcript> {
        // Indexers already have a rollout. Only consult the store if it moved.
        if let SessionLocator::CodexFile { id, file } = locator {
            if let Ok((_, transcript)) = CodexReader::parse_matching(file, id) {
                return Ok(transcript);
            }
            return self
                .codex
                .get_transcript_by_id(id)
                .map(|(_, transcript)| transcript);
        }
        Ok(self.get_meta_and_transcript(locator)?.1)
    }

    /// Fetch the full transcript along with refreshed metadata.
    pub fn get_meta_and_transcript(
        &self,
        locator: &SessionLocator,
    ) -> Result<(ConversationMeta, Transcript)> {
        match locator {
            SessionLocator::ClaudeFile { file, .. } => {
                let (mut meta, transcript) = ChatReader::parse_conversation_file(file)?;
                self.claude_desktop.annotate(&mut meta);
                Ok((meta, transcript))
            }
            SessionLocator::CodexFile { id, file } => self
                .codex
                .get_transcript_by_id(id)
                .or_else(|_| CodexReader::parse_matching(file, id)),
            SessionLocator::FactorySession { file, .. } => FactoryReader::parse_session_file(file),
            SessionLocator::FactoryMission { file, .. } => FactoryReader::parse_mission(file),
            SessionLocator::OpenCode { id, .. } => self.opencode.get_transcript_by_id(id),
            SessionLocator::Antigravity { file, .. } => self.antigravity.parse_file(file),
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
            Harness::Opencode | Harness::Antigravity => meta.created_at,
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
        self.list_archived_sessions(None)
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
