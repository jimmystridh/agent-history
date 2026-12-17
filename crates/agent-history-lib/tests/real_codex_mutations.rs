//! Runs every Codex mutation against a snapshot of the real `~/.codex` state
//! database and one copied rollout. Never touches the real files. Ignored by
//! default: `cargo test -p agent-history-lib --test real_codex_mutations -- --ignored`.

use agent_history_lib::{AgentHistory, CodexHome, CodexWriter, Harness, HistoryRoots};
use rusqlite::{Connection, OpenFlags};
use std::fs;
use std::path::PathBuf;

fn real_codex() -> PathBuf {
    dirs::home_dir().expect("home").join(".codex")
}

/// A small, closed, top-level live thread whose rollout exists.
fn pick_thread(real: &Connection) -> (String, PathBuf) {
    let mut stmt = real
        .prepare(
            "SELECT id, rollout_path FROM threads t
             WHERE archived = 0
               AND NOT EXISTS (SELECT 1 FROM thread_spawn_edges e WHERE e.child_thread_id = t.id)
             ORDER BY updated_at_ms DESC LIMIT 400",
        )
        .expect("query");
    let candidates: Vec<(String, PathBuf)> = stmt
        .query_map([], |row| {
            Ok((row.get(0)?, PathBuf::from(row.get::<_, String>(1)?)))
        })
        .expect("rows")
        .filter_map(Result::ok)
        .filter(|(id, path)| {
            path.exists()
                && !real_codex()
                    .join("thread-writer-locks")
                    .join(format!("{id}.lock"))
                    .exists()
        })
        .collect();
    candidates
        .into_iter()
        .min_by_key(|(_, path)| fs::metadata(path).map(|m| m.len()).unwrap_or(u64::MAX))
        .expect("a closed thread with a rollout")
}

#[test]
#[ignore]
fn every_mutation_works_against_the_real_codex_schema() {
    if !real_codex().join("state_5.sqlite").exists() {
        eprintln!("skipped: no Codex history on this machine");
        return;
    }
    let temp = tempfile::TempDir::new().expect("tempdir");
    let home = CodexHome::at(temp.path().join(".codex"));
    fs::create_dir_all(home.root()).expect("home");

    let real = Connection::open_with_flags(
        real_codex().join("state_5.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open real db");
    let (id, real_rollout) = pick_thread(&real);
    real.execute("VACUUM INTO ?1", [home.state_db().display().to_string()])
        .expect("snapshot state db");

    let relative = real_rollout
        .strip_prefix(real_codex())
        .expect("rollout under ~/.codex");
    let rollout = home.root().join(relative);
    fs::create_dir_all(rollout.parent().expect("parent")).expect("mkdir");
    fs::copy(&real_rollout, &rollout).expect("copy rollout");
    let snapshot = Connection::open(home.state_db()).expect("open snapshot");
    snapshot
        .execute(
            "UPDATE threads SET rollout_path = ?2 WHERE id = ?1",
            [id.as_str(), rollout.display().to_string().as_str()],
        )
        .expect("point snapshot at copy");
    // Children would point at real rollouts; detach them in the snapshot.
    snapshot
        .execute(
            "DELETE FROM thread_spawn_edges WHERE parent_thread_id = ?1",
            [&id],
        )
        .expect("detach children");
    drop(snapshot);

    let history = AgentHistory::with_roots(HistoryRoots::under_home(temp.path()));
    let turns_before = history
        .codex_reader()
        .get_transcript_by_id(&id)
        .expect("parse copy")
        .1
        .turns
        .len();

    let writer = CodexWriter::new(home.clone(), temp.path().join("backups"));
    writer
        .rename(&id, "agent-history test rename")
        .expect("rename");
    writer
        .repath(&id, "/tmp/agent-history-repath")
        .expect("repath");
    let copy = writer.duplicate(&id).expect("duplicate");
    writer.archive(&id).expect("archive");
    assert!(history
        .list_archived_sessions(Some(Harness::Codex))
        .iter()
        .any(|meta| meta.id == id));
    writer.unarchive(&id).expect("unarchive");

    let (meta, transcript) = history
        .codex_reader()
        .get_transcript_by_id(&id)
        .expect("parse after mutations");
    assert_eq!(
        meta.custom_title.as_deref(),
        Some("agent-history test rename")
    );
    assert_eq!(meta.path.as_deref(), Some("/tmp/agent-history-repath"));
    assert_eq!(transcript.turns.len(), turns_before, "transcript intact");
    let (copy_meta, copy_transcript) = history
        .codex_reader()
        .get_transcript_by_id(&copy.id)
        .expect("parse duplicate");
    assert_eq!(copy_meta.path.as_deref(), Some("/tmp/agent-history-repath"));
    assert_eq!(copy_transcript.turns.len(), turns_before);
    println!(
        "mutated copy of {id} ({turns_before} turns); duplicate {}",
        copy.id
    );
}
