//! Reader for OpenAI Codex history (`~/.codex`).
//!
//! Session metadata comes from Codex's `state_5.sqlite`; Transcripts from the
//! rollout files it points to. Rollouts the database does not know about
//! (pre-database history, failed migrations) are listed from their own
//! `session_meta` header. See ADR 0003.

use serde_json::Value;
use std::collections::HashSet;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

use crate::codex_parse::parse_codex_file;
use crate::codex_store::{read_thread, read_threads, rollout_lines, CodexHome, ThreadRow};
use crate::error::{HistoryError, Result};
use crate::formatting::{parse_rfc3339_ms, single_line};
use crate::harness::Harness;
use crate::reader::{line_timestamp, ConversationMeta};
use crate::session::{SessionKind, SessionScope};
use crate::transcript::Transcript;

pub struct CodexReader {
    home: CodexHome,
}

impl CodexReader {
    /// Reader over `~/.codex`.
    pub fn new() -> Self {
        Self::with_home(CodexHome::discover())
    }

    pub fn with_home(home: CodexHome) -> Self {
        Self { home }
    }

    pub fn home(&self) -> &CodexHome {
        &self.home
    }

    pub fn exists(&self) -> bool {
        self.home.sessions_dir().exists() || self.home.state_db().exists()
    }

    /// Top-level live Sessions.
    pub fn list_sessions(&self) -> Result<Vec<ConversationMeta>> {
        Ok(self.list_in_scope(SessionScope::Live))
    }

    /// Top-level archived Sessions.
    pub fn list_archived(&self) -> Result<Vec<ConversationMeta>> {
        Ok(self.list_in_scope(SessionScope::Archive))
    }

    fn list_in_scope(&self, scope: SessionScope) -> Vec<ConversationMeta> {
        let threads = read_threads(&self.home).unwrap_or_default();
        let known: HashSet<PathBuf> = threads
            .iter()
            .flat_map(|row| {
                let plain = row.rollout_path.clone();
                let compressed = PathBuf::from(format!("{}.zst", plain.display()));
                [plain, compressed]
            })
            .collect();
        let known_ids: HashSet<&str> = threads.iter().map(|row| row.id.as_str()).collect();
        let want_archived = scope == SessionScope::Archive;

        let mut list: Vec<ConversationMeta> = threads
            .iter()
            .filter(|row| row.archived == want_archived && !row.is_child)
            .filter_map(|row| Some(meta_from_thread(row, row.existing_rollout()?)))
            .collect();

        let orphan_root = match scope {
            SessionScope::Live => self.home.sessions_dir(),
            SessionScope::Archive => self.home.archived_dir(),
        };
        list.extend(
            rollout_files(&orphan_root)
                .filter(|path| !known.contains(path))
                .filter_map(|path| scan_rollout_head(&path))
                .filter(|meta| !known_ids.contains(meta.id.as_str())),
        );
        list
    }

    /// Parse a single Codex rollout file (plain or `.zst`) into its Transcript.
    pub fn parse_file(path: &Path) -> Result<(ConversationMeta, Transcript)> {
        let (header, transcript) = parse_codex_file(path)?;
        let id = header
            .id
            .unwrap_or_else(|| id_from_rollout_name(path).unwrap_or_default());
        let summary = transcript
            .first_user_text()
            .map(|text| single_line(text, 240));
        let meta = ConversationMeta {
            id,
            harness: Harness::Codex,
            path: header.cwd,
            created_at: header.created_at,
            file: path.to_path_buf(),
            summary,
            custom_title: None,
            updated_at: None,
            git_branch: header.git_branch,
            model: transcript.turns.iter().find_map(|turn| turn.model.clone()),
            kind: SessionKind::File,
            archived: false,
        };
        Ok((meta, transcript))
    }

    pub(crate) fn parse_matching(file: &Path, id: &str) -> Result<(ConversationMeta, Transcript)> {
        let session = Self::parse_file(file)?;
        if session.0.id != id {
            return Err(HistoryError::SessionNotFound(PathBuf::from(id)));
        }
        Ok(session)
    }

    /// The rollout file of a thread, live or archived.
    pub fn find_file_by_id(&self, id: &str) -> Option<PathBuf> {
        read_thread(&self.home, id)
            .and_then(|row| row.existing_rollout())
            .or_else(|| self.scan_for_rollout(id))
    }

    fn scan_for_rollout(&self, id: &str) -> Option<PathBuf> {
        [self.home.sessions_dir(), self.home.archived_dir()]
            .iter()
            .flat_map(|root| rollout_files(root))
            .find(|path| id_from_rollout_name(path).as_deref() == Some(id))
    }

    pub fn get_transcript_by_id(&self, id: &str) -> Result<(ConversationMeta, Transcript)> {
        let row = read_thread(&self.home, id);
        let file = row
            .as_ref()
            .and_then(ThreadRow::existing_rollout)
            .or_else(|| self.scan_for_rollout(id))
            .ok_or_else(|| HistoryError::SessionNotFound(PathBuf::from(id)))?;
        let (mut meta, transcript) = Self::parse_matching(&file, id)?;
        if let Some(row) = row {
            let model = meta.model.take();
            meta = meta_from_thread(&row, file);
            meta.model = meta.model.or(model);
        }
        Ok((meta, transcript))
    }
}

impl Default for CodexReader {
    fn default() -> Self {
        Self::new()
    }
}

fn meta_from_thread(row: &ThreadRow, file: PathBuf) -> ConversationMeta {
    ConversationMeta {
        id: row.id.clone(),
        harness: Harness::Codex,
        path: (!row.cwd.is_empty()).then(|| row.cwd.clone()),
        created_at: Some(row.created_at_ms),
        updated_at: Some(row.updated_at_ms),
        file,
        summary: (!row.title.trim().is_empty()).then(|| single_line(&row.title, 240)),
        custom_title: row.name.clone(),
        git_branch: row.git_branch.clone(),
        model: row.model.clone(),
        kind: SessionKind::File,
        archived: false,
    }
}

fn rollout_files(root: &Path) -> impl Iterator<Item = PathBuf> {
    WalkDir::new(root)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .filter(|path| {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            name.starts_with("rollout-")
                && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zst"))
        })
}

/// `rollout-2026-12-09T06-55-40-<uuid>.jsonl[.zst]` → `<uuid>`.
pub(crate) fn id_from_rollout_name(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let stem = name.trim_end_matches(".zst").trim_end_matches(".jsonl");
    let rest = stem.strip_prefix("rollout-")?;
    // The timestamp has a fixed width: YYYY-MM-DDTHH-MM-SS-
    rest.get(20..).map(String::from)
}

/// Metadata of a rollout Codex's database does not reference, from the first
/// lines of the file.
fn scan_rollout_head(path: &Path) -> Option<ConversationMeta> {
    let reader = rollout_lines(path).ok()?;
    let mut id: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut created_at: Option<i64> = None;
    let mut first_user: Option<String> = None;
    let mut git_branch: Option<String> = None;
    let mut has_data = false;

    for line in reader.lines().map_while(std::result::Result::ok).take(50) {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        has_data = true;
        let line_type = v.get("type").and_then(Value::as_str).unwrap_or("");
        let payload = v.get("payload").unwrap_or(&Value::Null);
        let text = |key: &str| payload.get(key).and_then(Value::as_str).map(String::from);
        if line_type == "session_meta" {
            id = id.or_else(|| text("id"));
            cwd = cwd.or_else(|| text("cwd"));
            created_at =
                created_at.or_else(|| text("timestamp").as_deref().and_then(parse_rfc3339_ms));
            git_branch = git_branch.or_else(|| {
                payload
                    .get("git")
                    .and_then(|g| g.get("branch"))
                    .and_then(Value::as_str)
                    .map(String::from)
            });
        }
        created_at = created_at.or_else(|| line_timestamp(&v));
        if first_user.is_none()
            && line_type == "event_msg"
            && payload.get("type").and_then(Value::as_str) == Some("user_message")
        {
            first_user = text("message");
        }
    }
    if !has_data {
        return None;
    }
    Some(ConversationMeta {
        id: id.or_else(|| id_from_rollout_name(path))?,
        harness: Harness::Codex,
        path: cwd,
        created_at,
        updated_at: None,
        file: path.to_path_buf(),
        summary: first_user.as_deref().map(|s| single_line(s, 240)),
        custom_title: None,
        git_branch,
        model: None,
        kind: SessionKind::File,
        archived: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn write_jsonl(lines: &[&str]) -> NamedTempFile {
        let mut file = tempfile::Builder::new()
            .prefix("codex-test-")
            .suffix(".jsonl")
            .tempfile()
            .unwrap();
        for line in lines {
            writeln!(file, "{}", line).unwrap();
        }
        file.flush().unwrap();
        file
    }

    #[test]
    fn rollout_name_yields_thread_id() {
        let path = Path::new(
            "/x/rollout-2026-12-09T06-55-40-01a2595f-3036-73e0-8376-06271218b02c.jsonl.zst",
        );
        assert_eq!(
            id_from_rollout_name(path).as_deref(),
            Some("01a2595f-3036-73e0-8376-06271218b02c")
        );
    }

    #[test]
    fn lists_database_threads_plus_unknown_rollouts() {
        use crate::codex_store::test_support::{create_state_db, insert_thread};
        let temp = tempfile::TempDir::new().expect("tempdir");
        let home = CodexHome::at(temp.path().to_path_buf());
        let day = home.sessions_dir().join("2026/01/02");
        std::fs::create_dir_all(&day).expect("day dir");
        let known = day.join("rollout-2026-01-02T10-00-00-known-id.jsonl");
        let orphan = day.join("rollout-2025-08-01T10-00-00-orphan-id.jsonl");
        let child = day.join("rollout-2026-01-02T10-05-00-child-id.jsonl");
        for (path, id) in [
            (&known, "known-id"),
            (&orphan, "orphan-id"),
            (&child, "child-id"),
        ] {
            std::fs::write(
                path,
                format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"/repo\"}}}}\n"),
            )
            .expect("write rollout");
        }
        let conn = create_state_db(&home);
        insert_thread(&conn, "known-id", &known, "/repo", "First prompt");
        insert_thread(&conn, "child-id", &child, "/repo", "sub task");
        conn.execute(
            "UPDATE threads SET name = 'My thread' WHERE id = 'known-id'",
            [],
        )
        .expect("name");
        conn.execute(
            "INSERT INTO thread_spawn_edges VALUES ('known-id','child-id','done')",
            [],
        )
        .expect("edge");

        let reader = CodexReader::with_home(home);
        let mut ids: Vec<String> = reader
            .list_sessions()
            .expect("list")
            .into_iter()
            .map(|meta| {
                if meta.id == "known-id" {
                    assert_eq!(meta.custom_title.as_deref(), Some("My thread"));
                    assert_eq!(meta.summary.as_deref(), Some("First prompt"));
                }
                meta.id
            })
            .collect();
        ids.sort();
        assert_eq!(
            ids,
            vec!["known-id", "orphan-id"],
            "child hidden, orphan listed"
        );
    }

    #[test]
    fn known_rollout_avoids_lookup_and_falls_back_only_to_the_same_session() {
        use crate::codex_store::test_support::{create_state_db, insert_thread};
        let home = tempfile::tempdir().unwrap();
        let roots = crate::HistoryRoots::under_home(home.path());
        let store = CodexHome::at(roots.codex_home.clone());
        let history = crate::AgentHistory::with_roots(roots);
        let file = home.path().join("original.jsonl");
        let record = |id: &str, text: &str| {
            format!(
            "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\"}}}}\n{{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"input_text\",\"text\":\"{text}\"}}]}}}}\n"
        )
        };
        let locator = crate::SessionLocator::CodexFile {
            id: "wanted".into(),
            file: file.clone(),
        };
        std::fs::write(&file, record("wanted", "listed")).unwrap();
        let current = home.path().join("current.jsonl");
        std::fs::write(&current, record("wanted", "moved")).unwrap();
        let db = create_state_db(&store);
        insert_thread(&db, "wanted", &current, "/project", "title");
        let read = || {
            history
                .get_transcript_for(&locator)
                .map(|t| t.first_user_text().unwrap().to_owned())
        };
        assert_eq!(read().unwrap(), "listed");
        std::fs::remove_file(&file).unwrap();
        assert_eq!(read().unwrap(), "moved");
        std::fs::write(&file, record("other", "wrong")).unwrap();
        assert_eq!(read().unwrap(), "moved");
        std::fs::write(&current, record("another", "wrong")).unwrap();
        assert!(read().is_err());
        assert!(history.get_meta_and_transcript(&locator).is_err());
    }

    #[test]
    fn parses_codex_session_messages() {
        let file = write_jsonl(&[
            r#"{"timestamp":"2025-11-03T16:01:03.760Z","type":"session_meta","payload":{"id":"abc-123","cwd":"/tmp/proj","git":{"branch":"main"}}}"#,
            r#"{"timestamp":"2025-11-03T16:02:01.771Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"hello world"}]}}"#,
            r#"{"timestamp":"2025-11-03T16:02:05.909Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"hi there"}]}}"#,
            r#"{"timestamp":"2025-11-03T16:03:00.000Z","type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":[\"zsh\",\"-lc\",\"ls\"]}","call_id":"c1"}}"#,
            r#"{"timestamp":"2025-11-03T16:03:01.000Z","type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"{\"output\":\"file.txt\"}"}}"#,
        ]);

        let (meta, transcript) = CodexReader::parse_file(file.path()).expect("parse");
        assert_eq!(meta.id, "abc-123");
        assert_eq!(meta.harness, Harness::Codex);
        assert_eq!(meta.path.as_deref(), Some("/tmp/proj"));
        assert_eq!(meta.summary.as_deref(), Some("hello world"));
        assert_eq!(transcript.turns.len(), 2, "user turn and assistant turn");
        let call = transcript.tool_calls().next().expect("shell call");
        assert_eq!(call.output.as_deref(), Some("file.txt"));
    }
}
