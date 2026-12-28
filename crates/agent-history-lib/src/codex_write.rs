//! Codex Session mutations, written directly into Codex's storage (ADR 0003).
//!
//! Every operation: checks the `threads` schema, holds the thread's writer
//! lock (refusing when Codex has it open), backs up the rollout before
//! rewriting it, and applies file and database changes together, undoing the
//! file side when the database transaction fails.

use chrono::{SecondsFormat, Utc};
use fs2::FileExt;
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::Value;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::codex_store::{existing_rollout, open_state_db, CodexHome};
use crate::error::{HistoryError, Result};
use crate::formatting::try_lossy_lines;
use crate::replace::write_like;

pub struct CodexWriter {
    home: CodexHome,
    backup_root: PathBuf,
}

/// A thread whose rollout agent-history wrote (a copy from another Harness),
/// to list in Codex.
#[derive(Debug, Clone)]
pub struct NewThread<'a> {
    pub id: &'a str,
    pub rollout: &'a Path,
    pub cwd: &'a str,
    pub title: &'a str,
    pub first_user_message: &'a str,
    pub created_ms: i64,
    pub updated_ms: i64,
}

/// Adds `thread` to Codex's `threads` table the way Codex records a thread of
/// its own, so its apps list it: the preview they filter on, the CLI as its
/// source, and the sandbox and approval settings of the latest thread.
pub fn register_thread(home: &CodexHome, thread: &NewThread) -> Result<()> {
    register_thread_with_provider(home, thread, "openai")
}

pub(crate) fn register_thread_with_provider(
    home: &CodexHome,
    thread: &NewThread,
    provider: &str,
) -> Result<()> {
    use rusqlite::types::Value as Sql;

    let mut conn = open_state_db(home, true)?;
    let tx = conn.transaction()?;
    let present: std::collections::HashSet<String> = tx
        .prepare("SELECT name FROM pragma_table_info('threads')")?
        .query_map([], |row| row.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    let (sandbox, approval): (String, String) = tx
        .query_row(
            "SELECT sandbox_policy, approval_mode FROM threads
             ORDER BY updated_at_ms DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or_else(|| (r#"{"type":"read-only"}"#.into(), "on-request".into()));
    let preview: String = thread.first_user_message.chars().take(400).collect();
    let text = |value: &str| Sql::Text(value.to_string());
    let values = [
        ("id", text(thread.id)),
        ("rollout_path", text(&thread.rollout.display().to_string())),
        ("created_at", Sql::Integer(thread.created_ms / 1000)),
        ("updated_at", Sql::Integer(thread.updated_ms / 1000)),
        ("created_at_ms", Sql::Integer(thread.created_ms)),
        ("updated_at_ms", Sql::Integer(thread.updated_ms)),
        ("recency_at", Sql::Integer(thread.updated_ms / 1000)),
        ("recency_at_ms", Sql::Integer(thread.updated_ms)),
        ("source", text("cli")),
        ("model_provider", text(provider)),
        ("cwd", text(thread.cwd)),
        ("title", text(thread.title)),
        ("sandbox_policy", text(&sandbox)),
        ("approval_mode", text(&approval)),
        ("has_user_event", Sql::Integer(1)),
        ("first_user_message", text(thread.first_user_message)),
        ("preview", text(&preview)),
        ("thread_source", text("user")),
        ("originator", text("codex_cli_rs")),
        ("history_mode", text("legacy")),
    ];
    let (columns, params): (Vec<&str>, Vec<Sql>) = values
        .into_iter()
        .filter(|(column, _)| present.contains(*column))
        .unzip();
    let sql = format!(
        "INSERT INTO threads ({}) VALUES ({})",
        columns
            .iter()
            .map(|column| format!("\"{column}\""))
            .collect::<Vec<_>>()
            .join(", "),
        vec!["?"; columns.len()].join(", ")
    );
    tx.execute(&sql, rusqlite::params_from_iter(params))?;
    tx.commit()?;
    Ok(())
}

/// What a mutation changed, for callers that refresh their views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexChange {
    pub id: String,
    pub rollout: PathBuf,
}

impl CodexWriter {
    pub fn new(home: CodexHome, backup_root: PathBuf) -> Self {
        Self { home, backup_root }
    }

    pub fn rename(&self, id: &str, name: &str) -> Result<CodexChange> {
        let name = name.trim();
        if name.is_empty() {
            return Err(HistoryError::Unsupported("name cannot be empty".into()));
        }
        let _lock = self.lock(id)?;
        let mut conn = open_state_db(&self.home, true)?;
        let rollout = self.rollout_of(&conn, id)?;
        let tx = conn.transaction()?;
        update_one(
            &tx,
            "UPDATE threads SET name = ?2 WHERE id = ?1",
            params![id, name],
        )?;
        tx.commit()?;
        self.append_session_index(id, name)?;
        Ok(CodexChange {
            id: id.into(),
            rollout,
        })
    }

    /// Archives the thread and its Child Sessions the way Codex does: the
    /// rollout moves to `archived_sessions/` under the same file name.
    pub fn archive(&self, id: &str) -> Result<CodexChange> {
        let ids = self.family(id)?;
        let _locks = ids
            .iter()
            .map(|id| self.lock(id))
            .collect::<Result<Vec<_>>>()?;
        let mut conn = open_state_db(&self.home, true)?;
        let archived_dir = self.home.archived_dir();
        fs::create_dir_all(&archived_dir)?;

        let mut moves: Vec<(PathBuf, PathBuf)> = Vec::new();
        let result = (|| -> Result<()> {
            let tx = conn.transaction()?;
            for thread in &ids {
                let Ok(from) = self.rollout_of(&tx, thread) else {
                    continue;
                };
                if from.starts_with(&archived_dir) {
                    continue;
                }
                let to = archived_dir.join(file_name(&from)?);
                if existing_rollout(&to).is_some() {
                    return Err(HistoryError::DestinationExists(to));
                }
                fs::rename(&from, &to)?;
                moves.push((from, to.clone()));
                update_one(
                    &tx,
                    "UPDATE threads SET archived = 1, archived_at = ?2, rollout_path = ?3 WHERE id = ?1",
                    params![thread, Utc::now().timestamp(), to.display().to_string()],
                )?;
            }
            tx.commit()?;
            Ok(())
        })();
        if result.is_err() {
            undo_moves(&moves);
        }
        result?;
        Ok(CodexChange {
            id: id.into(),
            rollout: moves.first().map(|(_, to)| to.clone()).unwrap_or_default(),
        })
    }

    /// Restores the thread and its Child Sessions to `sessions/YYYY/MM/DD/`,
    /// decompressing rollouts Codex has already compressed.
    pub fn unarchive(&self, id: &str) -> Result<CodexChange> {
        let ids = self.family(id)?;
        let _locks = ids
            .iter()
            .map(|id| self.lock(id))
            .collect::<Result<Vec<_>>>()?;
        let mut conn = open_state_db(&self.home, true)?;

        let mut created: Vec<(PathBuf, PathBuf)> = Vec::new();
        let result = (|| -> Result<()> {
            let tx = conn.transaction()?;
            for thread in &ids {
                let Ok(from) = self.rollout_of(&tx, thread) else {
                    continue;
                };
                if !from.starts_with(self.home.archived_dir()) {
                    continue;
                }
                let to = self.live_rollout_path(&from)?;
                if to.exists() {
                    return Err(HistoryError::DestinationExists(to));
                }
                fs::create_dir_all(to.parent().expect("dated directory"))?;
                restore_rollout(&from, &to)?;
                created.push((from, to.clone()));
                update_one(
                    &tx,
                    "UPDATE threads SET archived = 0, archived_at = NULL, rollout_path = ?2 WHERE id = ?1",
                    params![thread, to.display().to_string()],
                )?;
            }
            tx.commit()?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                for (from, _) in &created {
                    let _ = fs::remove_file(from);
                }
            }
            Err(error) => {
                for (_, to) in &created {
                    let _ = fs::remove_file(to);
                }
                return Err(error);
            }
        }
        Ok(CodexChange {
            id: id.into(),
            rollout: created
                .first()
                .map(|(_, to)| to.clone())
                .unwrap_or_default(),
        })
    }

    /// Copies the thread into a new one with a fresh id. The copy keeps its
    /// links to the original's Child Sessions rather than copying them.
    pub fn duplicate(&self, id: &str) -> Result<CodexChange> {
        let _lock = self.lock(id)?;
        let mut conn = open_state_db(&self.home, true)?;
        let source = self.rollout_of(&conn, id)?;
        let new_id = uuid::Uuid::now_v7().to_string();
        let now = Utc::now();
        let target = self
            .home
            .sessions_dir()
            .join(now.format("%Y/%m/%d").to_string())
            .join(format!(
                "rollout-{}-{new_id}.jsonl",
                now.format("%Y-%m-%dT%H-%M-%S")
            ));
        fs::create_dir_all(target.parent().expect("dated directory"))?;
        rewrite_rollout(&source, &target, |line| line.replace(id, &new_id))?;

        let result = (|| -> Result<()> {
            let tx = conn.transaction()?;
            copy_thread_row(&tx, id, &new_id, &target, now.timestamp_millis())?;
            tx.commit()?;
            Ok(())
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(&target);
            return Err(error);
        }
        Ok(CodexChange {
            id: new_id,
            rollout: target,
        })
    }

    /// Moves the thread (and its Child Sessions) to a new Working directory,
    /// keeping its id.
    pub fn repath(&self, id: &str, new_cwd: &str) -> Result<CodexChange> {
        let new_cwd = new_cwd.trim();
        if new_cwd.is_empty() {
            return Err(HistoryError::EmptyPath);
        }
        let ids = self.family(id)?;
        let _locks = ids
            .iter()
            .map(|id| self.lock(id))
            .collect::<Result<Vec<_>>>()?;
        let mut conn = open_state_db(&self.home, true)?;

        let mut rewritten: Vec<(PathBuf, PathBuf)> = Vec::new();
        let result = (|| -> Result<()> {
            let tx = conn.transaction()?;
            for thread in &ids {
                let Ok(rollout) = self.rollout_of(&tx, thread) else {
                    continue;
                };
                if rollout.extension().is_some_and(|ext| ext == "zst") {
                    return Err(HistoryError::Unsupported(
                        "unarchive this session before changing its directory".into(),
                    ));
                }
                let backup = self.backup(thread, &rollout)?;
                rewrite_rollout(&rollout, &rollout, |line| with_new_cwd(line, new_cwd))?;
                rewritten.push((backup, rollout));
                update_one(
                    &tx,
                    "UPDATE threads SET cwd = ?2 WHERE id = ?1",
                    params![thread, new_cwd],
                )?;
            }
            tx.commit()?;
            Ok(())
        })();
        if let Err(error) = result {
            for (backup, rollout) in &rewritten {
                let _ = fs::copy(backup, rollout);
            }
            return Err(error);
        }
        Ok(CodexChange {
            id: id.into(),
            rollout: rewritten
                .first()
                .map(|(_, rollout)| rollout.clone())
                .unwrap_or_default(),
        })
    }

    /// Whether Codex has the thread, or a Child Session that moves with it,
    /// open now, so changes to it would be refused.
    pub fn is_open(&self, id: &str) -> Result<bool> {
        for thread in self.family(id)? {
            match self.lock(&thread) {
                Ok(_) => {}
                Err(HistoryError::SessionOpen(_)) => return Ok(true),
                Err(error) => return Err(error),
            }
        }
        Ok(false)
    }

    fn lock(&self, id: &str) -> Result<Option<File>> {
        let path = self.home.writer_lock(id);
        if !path.exists() {
            return Ok(None);
        }
        let file = OpenOptions::new().read(true).write(true).open(&path)?;
        file.try_lock_exclusive()
            .map_err(|_| HistoryError::SessionOpen("Codex"))?;
        Ok(Some(file))
    }

    /// The thread plus its Child Sessions, which move with it.
    fn family(&self, id: &str) -> Result<Vec<String>> {
        let conn = open_state_db(&self.home, false)?;
        let mut ids = vec![id.to_string()];
        let mut frontier = vec![id.to_string()];
        while let Some(parent) = frontier.pop() {
            let mut stmt = conn.prepare(
                "SELECT child_thread_id FROM thread_spawn_edges WHERE parent_thread_id = ?1",
            )?;
            let children: Vec<String> = stmt
                .query_map([&parent], |row| row.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            for child in children {
                if !ids.contains(&child) {
                    ids.push(child.clone());
                    frontier.push(child);
                }
            }
        }
        Ok(ids)
    }

    fn rollout_of(&self, conn: &Connection, id: &str) -> Result<PathBuf> {
        let recorded: String = conn
            .query_row(
                "SELECT rollout_path FROM threads WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .map_err(|_| HistoryError::SessionNotFound(PathBuf::from(id)))?;
        existing_rollout(Path::new(&recorded))
            .ok_or_else(|| HistoryError::SessionNotFound(PathBuf::from(recorded)))
    }

    fn live_rollout_path(&self, archived: &Path) -> Result<PathBuf> {
        let name = file_name(archived)?;
        let name = name.trim_end_matches(".zst");
        // rollout-YYYY-MM-DDTHH-MM-SS-<id>.jsonl
        let date = name
            .strip_prefix("rollout-")
            .and_then(|rest| rest.get(..10))
            .ok_or_else(|| HistoryError::InvalidPath(archived.to_path_buf()))?;
        let mut dir = self.home.sessions_dir();
        for component in date.split('-') {
            dir = dir.join(component);
        }
        Ok(dir.join(name))
    }

    fn backup(&self, id: &str, rollout: &Path) -> Result<PathBuf> {
        let dir = self.backup_root.join("codex").join(id);
        fs::create_dir_all(&dir)?;
        let backup = dir.join(format!("{}.jsonl", Utc::now().format("%Y%m%dT%H%M%S%.3fZ")));
        fs::copy(rollout, &backup)?;
        Ok(backup)
    }

    fn append_session_index(&self, id: &str, name: &str) -> Result<()> {
        let mut index = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.home.session_index())?;
        let entry = serde_json::json!({
            "id": id,
            "thread_name": name,
            "updated_at": Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true),
        });
        writeln!(index, "{entry}")?;
        Ok(())
    }
}

fn update_one(tx: &Connection, sql: &str, params: impl rusqlite::Params) -> Result<()> {
    match tx.execute(sql, params)? {
        1 => Ok(()),
        _ => Err(HistoryError::UnrecognisedStorage(
            "Codex",
            "thread row not found while updating".into(),
        )),
    }
}

fn file_name(path: &Path) -> Result<String> {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(String::from)
        .ok_or_else(|| HistoryError::InvalidPath(path.to_path_buf()))
}

fn undo_moves(moves: &[(PathBuf, PathBuf)]) {
    for (from, to) in moves.iter().rev() {
        let _ = fs::rename(to, from);
    }
}

fn restore_rollout(from: &Path, to: &Path) -> Result<()> {
    let mut rollout = crate::codex_store::rollout_lines(from)?;
    write_like(from, to, |out| {
        std::io::copy(&mut rollout, out)?;
        Ok(())
    })
}

/// Writes `target` from `source` line by line through `map`.
fn rewrite_rollout(source: &Path, target: &Path, map: impl Fn(&str) -> String) -> Result<()> {
    let reader = crate::codex_store::rollout_lines(source)?;
    write_like(source, target, |out| {
        for line in try_lossy_lines(reader) {
            writeln!(out, "{}", map(&line?))?;
        }
        Ok(())
    })
}

/// A rollout line with its recorded Working directory replaced, or the line
/// unchanged when it records none.
fn with_new_cwd(line: &str, new_cwd: &str) -> String {
    let Ok(mut v) = serde_json::from_str::<Value>(line) else {
        return line.to_string();
    };
    let line_type = v.get("type").and_then(Value::as_str).unwrap_or("");
    if !matches!(line_type, "session_meta" | "turn_context") {
        return line.to_string();
    }
    let Some(payload) = v.get_mut("payload").and_then(Value::as_object_mut) else {
        return line.to_string();
    };
    let old = payload.get("cwd").and_then(Value::as_str).map(String::from);
    if old.is_none() {
        return line.to_string();
    }
    payload.insert("cwd".into(), Value::String(new_cwd.into()));
    if let Some(roots) = payload
        .get_mut("runtime_workspace_roots")
        .and_then(Value::as_array_mut)
    {
        for root in roots.iter_mut() {
            if root.as_str() == old.as_deref() {
                *root = Value::String(new_cwd.into());
            }
        }
    }
    v.to_string()
}

/// Inserts a copy of a `threads` row, carrying over every column Codex has,
/// including ones added after this code was written.
fn copy_thread_row(
    tx: &Transaction,
    id: &str,
    new_id: &str,
    rollout: &Path,
    now_ms: i64,
) -> Result<()> {
    let columns: Vec<String> = tx
        .prepare("SELECT name FROM pragma_table_info('threads')")?
        .query_map([], |row| row.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    let select: Vec<String> = columns
        .iter()
        .map(|column| match column.as_str() {
            "id" => "?2".into(),
            "rollout_path" => "?3".into(),
            "name" => {
                "CASE WHEN name IS NULL OR name = '' THEN NULL ELSE name || ' (copy)' END".into()
            }
            "created_at" | "updated_at" => "?4 / 1000".into(),
            "created_at_ms" | "updated_at_ms" | "recency_at_ms" => "?4".into(),
            "recency_at" => "?4 / 1000".into(),
            "archived" => "0".into(),
            "archived_at" => "NULL".into(),
            "is_pinned" => "0".into(),
            // Codex rebuilds its paginated projection from the rollout.
            "history_mode" => "'legacy'".into(),
            other => format!("\"{other}\""),
        })
        .collect();
    let quoted: Vec<String> = columns.iter().map(|c| format!("\"{c}\"")).collect();
    let sql = format!(
        "INSERT INTO threads ({}) SELECT {} FROM threads WHERE id = ?1",
        quoted.join(", "),
        select.join(", ")
    );
    update_one(
        tx,
        &sql,
        params![id, new_id, rollout.display().to_string(), now_ms],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex_store::test_support::{create_state_db, insert_thread};
    use crate::codex_store::{read_thread, read_threads};
    use tempfile::TempDir;

    struct Fixture {
        _temp: TempDir,
        home: CodexHome,
        writer: CodexWriter,
        rollout: PathBuf,
        conn: Connection,
    }

    const ID: &str = "01a00000-0000-7000-8000-000000000001";

    fn fixture() -> Fixture {
        let temp = TempDir::new().expect("tempdir");
        let home = CodexHome::at(temp.path().join(".codex"));
        let day = home.sessions_dir().join("2026/01/02");
        fs::create_dir_all(&day).expect("day dir");
        let rollout = day.join(format!("rollout-2026-01-02T10-00-00-{ID}.jsonl"));
        fs::write(
            &rollout,
            format!(
                "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{ID}\",\"cwd\":\"/old\",\"runtime_workspace_roots\":[\"/old\"]}}}}\n\
                 {{\"type\":\"turn_context\",\"payload\":{{\"cwd\":\"/old\",\"model\":\"gpt\"}}}}\n\
                 {{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"input_text\",\"text\":\"hi /old\"}}]}}}}\n"
            ),
        )
        .expect("write rollout");
        let conn = create_state_db(&home);
        insert_thread(&conn, ID, &rollout, "/old", "hi");
        let writer = CodexWriter::new(home.clone(), temp.path().join("backups"));
        Fixture {
            _temp: temp,
            home,
            writer,
            rollout,
            conn,
        }
    }

    #[test]
    fn rename_sets_name_and_appends_session_index() {
        let f = fixture();
        f.writer.rename(ID, "New name").expect("rename");
        let row = read_thread(&f.home, ID).expect("row");
        assert_eq!(row.name.as_deref(), Some("New name"));
        let index = fs::read_to_string(f.home.session_index()).expect("index");
        assert!(index.contains("\"thread_name\":\"New name\""));
    }

    #[test]
    fn archive_then_unarchive_round_trips_including_compressed() {
        let f = fixture();
        let archived = f.writer.archive(ID).expect("archive").rollout;
        assert!(!f.rollout.exists());
        assert!(archived.starts_with(f.home.archived_dir()));
        assert!(read_thread(&f.home, ID).expect("row").archived);

        // Codex later compresses archived rollouts in place.
        let compressed = PathBuf::from(format!("{}.zst", archived.display()));
        let data = zstd::encode_all(File::open(&archived).expect("open"), 3).expect("zstd");
        fs::write(&compressed, data).expect("write zst");
        fs::remove_file(&archived).expect("remove plain");

        let restored = f.writer.unarchive(ID).expect("unarchive").rollout;
        assert_eq!(restored, f.rollout, "back in its dated directory");
        assert!(fs::read_to_string(&restored)
            .expect("read")
            .contains("session_meta"));
        assert!(!compressed.exists());
        assert!(!read_thread(&f.home, ID).expect("row").archived);
    }

    #[test]
    fn archive_takes_child_sessions_along() {
        let f = fixture();
        let child_rollout = f
            .rollout
            .with_file_name("rollout-2026-01-02T10-01-00-child.jsonl");
        fs::write(&child_rollout, "{}\n").expect("child rollout");
        insert_thread(&f.conn, "child", &child_rollout, "/old", "sub");
        f.conn
            .execute(
                "INSERT INTO thread_spawn_edges VALUES (?1, 'child', 'done')",
                [ID],
            )
            .expect("edge");

        f.writer.archive(ID).expect("archive");
        assert!(read_thread(&f.home, "child").expect("child").archived);
        assert!(!child_rollout.exists());
    }

    #[test]
    fn repath_rewrites_meta_and_context_but_not_messages() {
        let f = fixture();
        f.writer.repath(ID, "/new").expect("repath");
        let text = fs::read_to_string(&f.rollout).expect("read");
        assert!(text.contains("\"cwd\":\"/new\""));
        assert!(!text.contains("\"cwd\":\"/old\""));
        assert!(text.contains("hi /old"), "message text untouched");
        assert!(text.contains("\"runtime_workspace_roots\":[\"/new\"]"));
        assert_eq!(read_thread(&f.home, ID).expect("row").cwd, "/new");
        let backups: Vec<_> = fs::read_dir(f._temp.path().join("backups/codex").join(ID))
            .expect("backup dir")
            .collect();
        assert_eq!(backups.len(), 1, "original rollout backed up");
    }

    #[test]
    fn duplicate_creates_new_thread_with_new_id_everywhere() {
        let f = fixture();
        f.conn
            .execute("UPDATE threads SET name = 'Orig' WHERE id = ?1", [ID])
            .expect("name");
        let change = f.writer.duplicate(ID).expect("duplicate");
        assert_ne!(change.id, ID);
        let text = fs::read_to_string(&change.rollout).expect("read copy");
        assert!(text.contains(&change.id));
        assert!(!text.contains(ID));
        let row = read_thread(&f.home, &change.id).expect("new row");
        assert_eq!(row.name.as_deref(), Some("Orig (copy)"));
        assert_eq!(row.cwd, "/old");
        assert_eq!(read_threads(&f.home).expect("rows").len(), 2);
    }

    #[test]
    fn a_rollout_that_cannot_be_read_to_its_end_is_not_cut_short() {
        let temp = tempfile::tempdir().expect("tempdir");
        let source = temp.path().join("rollout.jsonl.zst");
        let lines: String = (0..20_000).map(|n| format!("{{\"n\":{n}}}\n")).collect();
        let packed = zstd::encode_all(lines.as_bytes(), 0).expect("compress");
        fs::write(&source, &packed[..packed.len() / 2]).expect("write half");
        let target = temp.path().join("rollout.jsonl");
        fs::write(&target, "as it was").expect("write target");

        assert!(rewrite_rollout(&source, &target, str::to_string).is_err());
        assert!(restore_rollout(&source, &target).is_err());
        assert_eq!(fs::read_to_string(&target).expect("target"), "as it was");
        assert_eq!(fs::read_dir(temp.path()).expect("list").count(), 2);
    }

    #[test]
    fn refuses_when_codex_holds_the_writer_lock() {
        let f = fixture();
        let lock_path = f.home.writer_lock(ID);
        fs::create_dir_all(lock_path.parent().expect("lock dir")).expect("mkdir");
        let held = File::create(&lock_path).expect("lock file");
        held.lock_exclusive().expect("hold lock");

        let error = f.writer.rename(ID, "x").expect_err("locked");
        assert!(matches!(error, HistoryError::SessionOpen("Codex")));
        assert!(read_thread(&f.home, ID).expect("row").name.is_none());
    }

    #[test]
    fn reports_threads_codex_has_open_including_through_children() {
        let f = fixture();
        insert_thread(&f.conn, "child", &f.rollout, "/old", "sub");
        f.conn
            .execute(
                "INSERT INTO thread_spawn_edges VALUES (?1, 'child', 'done')",
                [ID],
            )
            .expect("edge");
        assert!(!f.writer.is_open(ID).expect("check"), "no lock files yet");

        let lock_path = f.home.writer_lock("child");
        fs::create_dir_all(lock_path.parent().expect("lock dir")).expect("mkdir");
        let held = File::create(&lock_path).expect("lock file");
        held.lock_exclusive().expect("hold lock");
        assert!(
            f.writer.is_open(ID).expect("check"),
            "a held Child Session blocks the parent"
        );

        FileExt::unlock(&held).expect("release");
        assert!(!f.writer.is_open(ID).expect("check"), "released");
        assert!(
            f.writer.archive(ID).is_ok(),
            "checking never leaves a lock behind"
        );
    }

    #[test]
    fn refuses_unrecognised_schema_without_touching_files() {
        let f = fixture();
        f.conn
            .execute_batch("ALTER TABLE threads DROP COLUMN archived_at;")
            .expect("drop column");
        let error = f.writer.archive(ID).expect_err("schema");
        assert!(matches!(error, HistoryError::UnrecognisedStorage(..)));
        assert!(f.rollout.exists(), "rollout not moved");
    }

    #[test]
    fn failed_database_update_moves_rollout_back() {
        let f = fixture();
        f.conn
            .execute_batch(
                "CREATE TRIGGER refuse BEFORE UPDATE ON threads BEGIN SELECT RAISE(ABORT, 'no'); END;",
            )
            .expect("trigger");
        f.writer.archive(ID).expect_err("db refuses");
        assert!(f.rollout.exists(), "rollout restored");
        assert!(!f
            .home
            .archived_dir()
            .join(file_name(&f.rollout).unwrap())
            .exists());
    }
}
