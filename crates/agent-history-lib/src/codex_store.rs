//! Codex's own thread store under `~/.codex`: thread metadata in
//! `state_5.sqlite`, Transcripts in rollout files (see ADR 0003).

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::{HistoryError, Result};

pub(crate) const STATE_DB: &str = "state_5.sqlite";

/// Columns of `threads` agent-history reads or writes. Anything missing means
/// Codex changed its schema in a way we do not understand.
pub(crate) const THREAD_COLUMNS: [&str; 13] = [
    "id",
    "rollout_path",
    "created_at",
    "updated_at",
    "created_at_ms",
    "updated_at_ms",
    "cwd",
    "title",
    "name",
    "archived",
    "archived_at",
    "git_branch",
    "model",
];

/// The parts of Codex's `state_5.sqlite` schema agent-history relies on, for
/// fixtures and tests.
#[cfg(any(test, feature = "fixtures"))]
pub(crate) const CODEX_STATE_SCHEMA: &str = "
    CREATE TABLE _sqlx_migrations (version INTEGER PRIMARY KEY);
    INSERT INTO _sqlx_migrations VALUES (64);
    CREATE TABLE threads (
        id TEXT PRIMARY KEY, rollout_path TEXT NOT NULL,
        created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
        source TEXT NOT NULL DEFAULT 'cli', model_provider TEXT NOT NULL DEFAULT 'openai',
        cwd TEXT NOT NULL, title TEXT NOT NULL,
        archived INTEGER NOT NULL DEFAULT 0, archived_at INTEGER,
        git_branch TEXT, model TEXT, created_at_ms INTEGER, updated_at_ms INTEGER, name TEXT,
        sandbox_policy TEXT NOT NULL DEFAULT '{\"type\":\"read-only\"}',
        approval_mode TEXT NOT NULL DEFAULT 'on-request',
        has_user_event INTEGER NOT NULL DEFAULT 0,
        first_user_message TEXT NOT NULL DEFAULT '', preview TEXT NOT NULL DEFAULT '',
        recency_at INTEGER NOT NULL DEFAULT 0, recency_at_ms INTEGER NOT NULL DEFAULT 0,
        thread_source TEXT, originator TEXT, history_mode TEXT NOT NULL DEFAULT 'legacy');
    CREATE TABLE thread_spawn_edges (
        parent_thread_id TEXT NOT NULL, child_thread_id TEXT NOT NULL PRIMARY KEY,
        status TEXT NOT NULL);";

/// Layout of a Codex home directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexHome {
    root: PathBuf,
}

impl CodexHome {
    pub fn discover() -> Self {
        Self::at(
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from(""))
                .join(".codex"),
        )
    }

    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.root.join("sessions")
    }

    pub fn archived_dir(&self) -> PathBuf {
        self.root.join("archived_sessions")
    }

    pub fn state_db(&self) -> PathBuf {
        self.root.join(STATE_DB)
    }

    pub fn session_index(&self) -> PathBuf {
        self.root.join("session_index.jsonl")
    }

    pub fn writer_lock(&self, id: &str) -> PathBuf {
        self.root
            .join("thread-writer-locks")
            .join(format!("{id}.lock"))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ThreadRow {
    pub id: String,
    pub rollout_path: PathBuf,
    pub cwd: String,
    pub title: String,
    pub name: Option<String>,
    pub archived: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub git_branch: Option<String>,
    pub model: Option<String>,
    pub is_child: bool,
}

impl ThreadRow {
    /// The rollout as it exists on disk: Codex compresses archived rollouts
    /// to `.jsonl.zst` without updating `rollout_path`.
    pub fn existing_rollout(&self) -> Option<PathBuf> {
        existing_rollout(&self.rollout_path)
    }
}

pub(crate) fn existing_rollout(path: &Path) -> Option<PathBuf> {
    if path.exists() {
        return Some(path.to_path_buf());
    }
    let compressed = PathBuf::from(format!("{}.zst", path.display()));
    compressed.exists().then_some(compressed)
}

pub(crate) fn open_state_db(home: &CodexHome, writable: bool) -> Result<Connection> {
    let flags = if writable {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX
    };
    let conn = Connection::open_with_flags(home.state_db(), flags)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    verify_thread_schema(&conn)?;
    Ok(conn)
}

pub(crate) fn verify_thread_schema(conn: &Connection) -> Result<()> {
    let present: HashSet<String> = conn
        .prepare("SELECT name FROM pragma_table_info('threads')")?
        .query_map([], |row| row.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    let missing: Vec<&str> = THREAD_COLUMNS
        .iter()
        .copied()
        .filter(|column| !present.contains(*column))
        .collect();
    let has_edges: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'thread_spawn_edges'",
            [],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    if missing.is_empty() && has_edges {
        return Ok(());
    }
    let migration: Option<i64> = conn
        .query_row("SELECT max(version) FROM _sqlx_migrations", [], |row| {
            row.get(0)
        })
        .optional()
        .ok()
        .flatten()
        .flatten();
    Err(HistoryError::UnrecognisedStorage(
        "Codex",
        format!(
            "migration {}, missing {}",
            migration.map_or("unknown".into(), |m| m.to_string()),
            if has_edges {
                missing.join(", ")
            } else {
                "thread_spawn_edges".into()
            }
        ),
    ))
}

/// All threads Codex knows about, or `None` when its database is absent or
/// in a shape we do not understand (callers then fall back to rollouts).
pub(crate) fn read_threads(home: &CodexHome) -> Option<Vec<ThreadRow>> {
    if !home.state_db().exists() {
        return None;
    }
    let conn = open_state_db(home, false).ok()?;
    let mut stmt = conn
        .prepare(
            "SELECT t.id, t.rollout_path, t.cwd, t.title, t.name, t.archived,
                    coalesce(t.created_at_ms, t.created_at * 1000),
                    coalesce(t.updated_at_ms, t.updated_at * 1000),
                    t.git_branch, t.model,
                    EXISTS (SELECT 1 FROM thread_spawn_edges e WHERE e.child_thread_id = t.id)
             FROM threads t",
        )
        .ok()?;
    let rows = stmt
        .query_map([], |row| {
            Ok(ThreadRow {
                id: row.get(0)?,
                rollout_path: PathBuf::from(row.get::<_, String>(1)?),
                cwd: row.get(2)?,
                title: row.get(3)?,
                name: row
                    .get::<_, Option<String>>(4)?
                    .filter(|n| !n.trim().is_empty()),
                archived: row.get::<_, i64>(5)? != 0,
                created_at_ms: row.get(6)?,
                updated_at_ms: row.get(7)?,
                git_branch: row.get::<_, Option<String>>(8)?.filter(|b| !b.is_empty()),
                model: row.get::<_, Option<String>>(9)?.filter(|m| !m.is_empty()),
                is_child: row.get(10)?,
            })
        })
        .ok()?
        .filter_map(std::result::Result::ok)
        .collect();
    Some(rows)
}

pub(crate) fn read_thread(home: &CodexHome, id: &str) -> Option<ThreadRow> {
    read_threads(home)?.into_iter().find(|row| row.id == id)
}

/// Line reader over a rollout, transparently decompressing `.zst`.
pub(crate) fn rollout_lines(path: &Path) -> std::io::Result<Box<dyn BufRead>> {
    let file = File::open(path)?;
    let is_compressed = path.extension().is_some_and(|ext| ext == "zst");
    let reader: Box<dyn Read> = if is_compressed {
        Box::new(zstd::Decoder::new(file)?)
    } else {
        Box::new(file)
    };
    Ok(Box::new(BufReader::new(reader)))
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    /// Creates a minimal `state_5.sqlite` with the columns we rely on.
    pub fn create_state_db(home: &CodexHome) -> Connection {
        std::fs::create_dir_all(home.root()).expect("codex home");
        let conn = Connection::open(home.state_db()).expect("open state db");
        conn.execute_batch(CODEX_STATE_SCHEMA)
            .expect("create schema");
        conn
    }

    pub fn insert_thread(conn: &Connection, id: &str, rollout: &Path, cwd: &str, title: &str) {
        conn.execute(
            "INSERT INTO threads (id, rollout_path, created_at, updated_at, created_at_ms,
                                  updated_at_ms, cwd, title)
             VALUES (?1, ?2, 1700000000, 1700000100, 1700000000000, 1700000100000, ?3, ?4)",
            rusqlite::params![id, rollout.display().to_string(), cwd, title],
        )
        .expect("insert thread");
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn reads_threads_and_marks_children() {
        let temp = TempDir::new().expect("tempdir");
        let home = CodexHome::at(temp.path().to_path_buf());
        let conn = create_state_db(&home);
        insert_thread(&conn, "parent", Path::new("/r/p.jsonl"), "/repo", "Fix it");
        insert_thread(&conn, "child", Path::new("/r/c.jsonl"), "/repo", "sub");
        conn.execute(
            "INSERT INTO thread_spawn_edges VALUES ('parent', 'child', 'done')",
            [],
        )
        .expect("edge");
        conn.execute("UPDATE threads SET name = 'Named' WHERE id = 'parent'", [])
            .expect("name");

        let rows = read_threads(&home).expect("rows");
        let parent = rows.iter().find(|r| r.id == "parent").expect("parent");
        assert_eq!(parent.name.as_deref(), Some("Named"));
        assert!(!parent.is_child);
        assert!(
            rows.iter()
                .find(|r| r.id == "child")
                .expect("child")
                .is_child
        );
    }

    #[test]
    fn unknown_schema_is_refused_with_migration_number() {
        let temp = TempDir::new().expect("tempdir");
        let home = CodexHome::at(temp.path().to_path_buf());
        let conn = create_state_db(&home);
        conn.execute_batch("ALTER TABLE threads DROP COLUMN name;")
            .expect("drop column");

        let error = open_state_db(&home, false).expect_err("schema mismatch");
        assert!(error.to_string().contains("migration 64"), "{error}");
        assert!(error.to_string().contains("name"), "{error}");
        assert!(read_threads(&home).is_none(), "readers fall back");
    }

    #[test]
    fn archived_rollout_resolves_to_compressed_file() {
        let temp = TempDir::new().expect("tempdir");
        let plain = temp.path().join("rollout.jsonl");
        let compressed = temp.path().join("rollout.jsonl.zst");
        let data = zstd::encode_all(&b"{\"a\":1}\n"[..], 3).expect("compress");
        std::fs::write(&compressed, data).expect("write");

        let resolved = existing_rollout(&plain).expect("resolved");
        assert_eq!(resolved, compressed);
        let mut line = String::new();
        rollout_lines(&resolved)
            .expect("open")
            .read_line(&mut line)
            .expect("read");
        assert_eq!(line.trim(), "{\"a\":1}");
    }
}
