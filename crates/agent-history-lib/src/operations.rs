//! What can be done to a Session, and doing it, independent of Harness.
//!
//! Frontends ask [`AgentHistory::supports`] before offering an action and
//! call the matching method; neither needs to know which Harness backs the
//! Session.

use std::path::PathBuf;

use crate::antigravity_write::AntigravityWriter;
use crate::codex_write::CodexWriter;
use crate::error::{HistoryError, Result};
use crate::harness::Harness;
use crate::index::update_custom_title;
use crate::paths::archive_root_dir;
use crate::reader::ConversationMeta;
use crate::session::SessionKind;
use crate::unified::AgentHistory;
use crate::writer::{
    archive_session, duplicate_session, rename_session, repath_session, unarchive_session,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SessionOperation {
    Resume,
    Rename,
    Archive,
    Unarchive,
    Duplicate,
    Repath,
    Transfer,
    ExportHtml,
}

impl SessionOperation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Resume => "Resume",
            Self::Rename => "Rename",
            Self::Archive => "Archive",
            Self::Unarchive => "Unarchive",
            Self::Duplicate => "Duplicate",
            Self::Repath => "Change directory",
            Self::Transfer => "Transfer",
            Self::ExportHtml => "Export HTML",
        }
    }
}

/// Why a Session cannot be changed right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocker {
    /// An app has it open and would write over the change, such as a Codex
    /// CLI still running it in a terminal.
    OpenIn(&'static str),
    /// Its agent is still working on it.
    RunningIn(&'static str),
}

impl Blocker {
    /// Says why `verb` (such as "archive") cannot be done, and what to do.
    pub fn reason(self, verb: &str) -> String {
        match self {
            Self::OpenIn(app) => format!("Open in {app}: close it there to {verb}"),
            Self::RunningIn(app) => {
                format!("Still running in {app}: wait until it is idle to {verb}")
            }
        }
    }
}

/// The Session a mutation produced or moved: refresh views from this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutationOutcome {
    pub id: String,
    pub file: PathBuf,
}

impl AgentHistory {
    pub fn is_archived(&self, meta: &ConversationMeta) -> bool {
        match meta.harness {
            Harness::Claude if meta.kind == SessionKind::Cowork => meta.archived,
            Harness::Claude => meta
                .file
                .starts_with(archive_root_dir(self.claude_projects_dir())),
            Harness::Codex => meta
                .file
                .starts_with(self.codex_reader().home().archived_dir()),
            Harness::Antigravity => meta.archived,
            Harness::Droid | Harness::Opencode => false,
        }
    }

    /// What makes changes to this Session be refused right now.
    pub fn blocker(&self, meta: &ConversationMeta) -> Option<Blocker> {
        match meta.harness {
            Harness::Codex => self
                .codex_writer()
                .is_open(&meta.id)
                .unwrap_or(false)
                .then_some(Blocker::OpenIn("Codex")),
            Harness::Antigravity => self
                .antigravity_writer()
                .is_running(&meta.id)
                .unwrap_or(false)
                .then_some(Blocker::RunningIn("Antigravity")),
            _ => None,
        }
    }

    pub fn supports(&self, meta: &ConversationMeta, operation: SessionOperation) -> bool {
        let writable =
            matches!(meta.harness, Harness::Claude | Harness::Codex) && meta.kind.is_writable();
        let archivable = writable || meta.harness == Harness::Antigravity;
        let archived = self.is_archived(meta);
        match operation {
            SessionOperation::Resume => meta.kind.supports_resume() && !archived,
            SessionOperation::Rename => archivable && !archived,
            SessionOperation::Duplicate | SessionOperation::Repath => writable && !archived,
            SessionOperation::Archive => archivable && !archived,
            SessionOperation::Unarchive => archivable && archived,
            SessionOperation::Transfer => !meta.kind.is_factory_mission(),
            SessionOperation::ExportHtml => true,
        }
    }

    pub fn rename(&self, meta: &ConversationMeta, name: &str) -> Result<MutationOutcome> {
        self.require(meta, SessionOperation::Rename)?;
        match meta.harness {
            Harness::Codex => self.codex_writer().rename(&meta.id, name).map(Into::into),
            Harness::Antigravity => self.antigravity_writer().rename(&meta.id, name),
            _ => {
                let action = rename_session(&meta.file, name)?;
                // The sessions index is a cache Claude rebuilds; a stale title
                // there is cosmetic.
                let _ = update_custom_title(&action.new_path, name);
                Ok(self.claude_outcome(meta, action.new_path))
            }
        }
    }

    pub fn archive(&self, meta: &ConversationMeta) -> Result<MutationOutcome> {
        self.require(meta, SessionOperation::Archive)?;
        match meta.harness {
            Harness::Codex => self.codex_writer().archive(&meta.id).map(Into::into),
            Harness::Antigravity => self.antigravity_writer().archive(&meta.id),
            _ => {
                let action = archive_session(&meta.file, self.claude_projects_dir())?;
                Ok(self.claude_outcome(meta, action.new_path))
            }
        }
    }

    pub fn unarchive(&self, meta: &ConversationMeta) -> Result<MutationOutcome> {
        self.require(meta, SessionOperation::Unarchive)?;
        match meta.harness {
            Harness::Codex => self.codex_writer().unarchive(&meta.id).map(Into::into),
            Harness::Antigravity => self.antigravity_writer().unarchive(&meta.id),
            _ => {
                let projects = self.claude_projects_dir();
                let action = unarchive_session(&meta.file, &archive_root_dir(projects), projects)?;
                Ok(self.claude_outcome(meta, action.new_path))
            }
        }
    }

    pub fn duplicate(&self, meta: &ConversationMeta) -> Result<MutationOutcome> {
        self.require(meta, SessionOperation::Duplicate)?;
        match meta.harness {
            Harness::Codex => self.codex_writer().duplicate(&meta.id).map(Into::into),
            _ => {
                let action = duplicate_session(&meta.file, meta.summary.as_deref())?;
                let id = action
                    .new_path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or_default()
                    .to_string();
                Ok(MutationOutcome {
                    id,
                    file: action.new_path,
                })
            }
        }
    }

    pub fn repath(&self, meta: &ConversationMeta, new_cwd: &str) -> Result<MutationOutcome> {
        self.require(meta, SessionOperation::Repath)?;
        match meta.harness {
            Harness::Codex => self
                .codex_writer()
                .repath(&meta.id, new_cwd)
                .map(Into::into),
            _ => {
                let action = repath_session(&meta.file, new_cwd, self.claude_projects_dir())?;
                Ok(self.claude_outcome(meta, action.new_path))
            }
        }
    }

    fn require(&self, meta: &ConversationMeta, operation: SessionOperation) -> Result<()> {
        if self.supports(meta, operation) {
            return Ok(());
        }
        Err(HistoryError::Unsupported(format!(
            "{} is not available for this {} session",
            operation.label(),
            meta.harness.label()
        )))
    }

    fn antigravity_writer(&self) -> AntigravityWriter {
        AntigravityWriter::new(
            self.antigravity_reader().home().to_path_buf(),
            self.data_dir().join("backups"),
        )
    }

    fn codex_writer(&self) -> CodexWriter {
        CodexWriter::new(
            self.codex_reader().home().clone(),
            self.data_dir().join("backups"),
        )
    }

    fn claude_outcome(&self, meta: &ConversationMeta, file: PathBuf) -> MutationOutcome {
        MutationOutcome {
            id: meta.id.clone(),
            file,
        }
    }
}

impl From<crate::codex_write::CodexChange> for MutationOutcome {
    fn from(change: crate::codex_write::CodexChange) -> Self {
        Self {
            id: change.id,
            file: change.rollout,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SessionKind;
    use crate::unified::HistoryRoots;
    use tempfile::TempDir;

    fn meta(harness: Harness, file: PathBuf, kind: SessionKind) -> ConversationMeta {
        ConversationMeta {
            id: "id".into(),
            harness,
            path: Some("/repo".into()),
            created_at: None,
            updated_at: None,
            file,
            summary: None,
            custom_title: None,
            git_branch: None,
            model: None,
            kind,
            archived: false,
        }
    }

    #[test]
    fn capabilities_follow_harness_and_archive_state() {
        let temp = TempDir::new().expect("tempdir");
        let roots = HistoryRoots::under_home(temp.path());
        let history = AgentHistory::with_roots(roots.clone());
        let codex_live = meta(
            Harness::Codex,
            roots.codex_home.join("sessions/x.jsonl"),
            SessionKind::File,
        );
        let codex_archived = meta(
            Harness::Codex,
            roots.codex_home.join("archived_sessions/x.jsonl.zst"),
            SessionKind::File,
        );
        let droid = meta(
            Harness::Droid,
            temp.path().join("d.jsonl"),
            SessionKind::File,
        );
        let mission = meta(
            Harness::Droid,
            temp.path().join("m"),
            SessionKind::FactoryMission,
        );

        assert!(history.supports(&codex_live, SessionOperation::Rename));
        assert!(history.supports(&codex_live, SessionOperation::Archive));
        assert!(!history.supports(&codex_live, SessionOperation::Unarchive));
        assert!(history.supports(&codex_archived, SessionOperation::Unarchive));
        assert!(!history.supports(&codex_archived, SessionOperation::Resume));
        assert!(!history.supports(&droid, SessionOperation::Rename));
        let antigravity = meta(
            Harness::Antigravity,
            temp.path().join("conversations/a.db"),
            SessionKind::File,
        );
        assert!(history.supports(&antigravity, SessionOperation::Rename));
        assert!(!history.supports(&antigravity, SessionOperation::Duplicate));
        assert!(!history.supports(&antigravity, SessionOperation::Repath));
        assert!(history.supports(&droid, SessionOperation::Resume));
        assert!(!history.supports(&mission, SessionOperation::Resume));
        assert!(!history.supports(&mission, SessionOperation::Transfer));
        assert!(history.supports(&mission, SessionOperation::ExportHtml));
    }

    #[test]
    fn unsupported_operation_is_refused_before_touching_storage() {
        let temp = TempDir::new().expect("tempdir");
        let history = AgentHistory::with_roots(HistoryRoots::under_home(temp.path()));
        let droid = meta(
            Harness::Droid,
            temp.path().join("d.jsonl"),
            SessionKind::File,
        );
        let error = history.rename(&droid, "x").expect_err("unsupported");
        assert!(matches!(error, HistoryError::Unsupported(_)), "{error}");
    }
}
