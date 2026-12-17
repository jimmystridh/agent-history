//! Parses the newest local Sessions of every Harness. Needs real history, so
//! it is ignored by default: `cargo test -p agent-history-lib -- --ignored`.

use agent_history_lib::{AgentHistory, Harness, ToolKind, ToolStatus};
use std::collections::HashMap;

#[test]
#[ignore]
fn newest_sessions_of_every_harness_parse_into_transcripts() {
    let history = AgentHistory::new();
    for harness in Harness::all() {
        let mut sessions = history.list_sessions(Some(*harness));
        sessions.sort_by_key(|meta| std::cmp::Reverse(meta.created_at));
        let mut kinds: HashMap<ToolKind, usize> = HashMap::new();
        let (mut turns, mut running, mut parsed) = (0, 0, 0);
        for meta in sessions.iter().take(40) {
            let transcript = history
                .get_transcript_for(&meta.locator())
                .unwrap_or_else(|e| panic!("{} {}: {e}", harness.label(), meta.id));
            parsed += 1;
            turns += transcript.turns.len();
            for call in transcript.tool_calls() {
                *kinds.entry(call.kind).or_default() += 1;
                running += usize::from(call.status == ToolStatus::Running);
            }
        }
        println!(
            "{:<12} sessions={parsed:<3} turns={turns:<6} running={running:<4} kinds={kinds:?}",
            harness.label()
        );
    }
}

#[test]
#[ignore]
fn codex_read_model_lists_named_live_and_archived_threads() {
    let history = AgentHistory::new();
    let live = history.list_sessions(Some(Harness::Codex));
    let archived = history.list_archived_sessions(Some(Harness::Codex));
    let named = live.iter().filter(|m| m.custom_title.is_some()).count();
    println!(
        "codex live={} named={named} archived={}",
        live.len(),
        archived.len()
    );
    let Some(first_archived) = archived.first() else {
        eprintln!("skipped: no archived Codex threads on this machine");
        return;
    };
    let transcript = history
        .get_transcript_for(&first_archived.locator())
        .expect("archived transcript");
    println!(
        "archived {} turns={}",
        first_archived.file.display(),
        transcript.turns.len()
    );
}

#[test]
#[ignore]
fn projects_collapse_subdirectories_and_worktrees() {
    use agent_history_lib::ProjectResolver;
    use std::collections::HashMap;
    let history = AgentHistory::new();
    let sessions = history.list_sessions(None);
    let resolver = ProjectResolver::new();
    let started = std::time::Instant::now();
    let mut projects: HashMap<String, usize> = HashMap::new();
    let mut directories = std::collections::HashSet::new();
    for meta in &sessions {
        directories.insert(meta.path.clone());
        *projects
            .entry(resolver.resolve(meta.path.as_deref()).name())
            .or_default() += 1;
    }
    let mut top: Vec<_> = projects.iter().collect();
    top.sort_by(|a, b| b.1.cmp(a.1));
    println!(
        "{} sessions, {} directories, {} projects in {:?}; top: {:?}",
        sessions.len(),
        directories.len(),
        projects.len(),
        started.elapsed(),
        &top[..top.len().min(8)]
    );
}

#[test]
#[ignore]
fn tailing_the_newest_claude_session_costs_only_new_bytes() {
    use agent_history_lib::TailChange;
    use std::time::{Duration, Instant};
    let history = AgentHistory::new();
    let Some(newest) = history
        .list_sessions(Some(Harness::Claude))
        .into_iter()
        .max_by_key(|meta| {
            std::fs::metadata(&meta.file)
                .and_then(|m| m.modified())
                .ok()
        })
    else {
        eprintln!("skipped: no Claude Code sessions on this machine");
        return;
    };
    let started = Instant::now();
    let mut tail = history.tail(&newest.locator()).expect("tail");
    let opened = started.elapsed();
    let mut changes = Vec::new();
    for _ in 0..6 {
        std::thread::sleep(Duration::from_millis(500));
        let poll = Instant::now();
        let change = tail.poll(&history).expect("poll");
        changes.push((change, poll.elapsed()));
    }
    println!(
        "{} ({} bytes): open {:?}, {} turns; polls {:?}",
        newest.file.display(),
        std::fs::metadata(&newest.file)
            .map(|m| m.len())
            .unwrap_or(0),
        opened,
        tail.transcript().turns.len(),
        changes
    );
    assert!(changes
        .iter()
        .all(|(change, _)| *change != TailChange::Reloaded));
}

/// `AH_INDEX_PATH=/tmp/x.sqlite cargo test --release --test real_history building -- --ignored --nocapture`
#[test]
#[ignore]
fn building_the_search_index_over_real_history() {
    use agent_history_lib::SearchIndex;
    use std::time::Instant;
    let Ok(path) = std::env::var("AH_INDEX_PATH") else {
        eprintln!("skipped: set AH_INDEX_PATH to build an index over real history");
        return;
    };
    let history = AgentHistory::new();
    let sessions = history.list_sessions(None);
    let index = SearchIndex::open(std::path::Path::new(&path)).expect("open");
    let started = Instant::now();
    let mut last = 0;
    let stats = index
        .sync(&history, &sessions, |p| {
            if p.done >= last + 1000 || p.done == p.total {
                last = p.done;
                println!("{}/{} after {:?}", p.done, p.total, started.elapsed());
            }
        })
        .expect("sync");
    let built = started.elapsed();
    let resync = Instant::now();
    let again = index.sync(&history, &sessions, |_| {}).expect("resync");
    let resynced = resync.elapsed();
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    for query in ["fn verify_signature", "flaky", "retry", "tremendous"] {
        let search = Instant::now();
        let hits = index.search(query, 20).expect("search");
        println!(
            "{query:?}: {} hits in {:?}; first: {:?}",
            hits.len(),
            search.elapsed(),
            hits.first().map(|h| &h.snippet)
        );
    }
    println!(
        "{stats:?} in {built:?}; resync {again:?} in {resynced:?}; {} MB",
        size / 1_000_000
    );
}

#[test]
#[ignore]
fn antigravity_conversations_list_with_titles_and_parse() {
    let history = AgentHistory::new();
    let started = std::time::Instant::now();
    let sessions = history.list_sessions(Some(Harness::Antigravity));
    let listed_in = started.elapsed();
    let titled = sessions.iter().filter(|m| m.custom_title.is_some()).count();
    let mut calls = 0;
    let mut empty = 0;
    for meta in &sessions {
        let transcript = history
            .get_transcript_for(&meta.locator())
            .unwrap_or_else(|e| panic!("{}: {e}", meta.id));
        calls += transcript.tool_calls().count();
        empty += usize::from(transcript.turns.is_empty());
    }
    println!(
        "antigravity sessions={} titled={titled} tool_calls={calls} empty={empty} listed_in={listed_in:?}",
        sessions.len()
    );
    for meta in sessions
        .iter()
        .filter(|m| m.created_at.is_none() || m.custom_title.is_none())
        .take(8)
    {
        println!(
            "  {} created={:?} title={:?} summary={:?} file={}",
            meta.id,
            meta.created_at,
            meta.custom_title,
            meta.summary.as_deref().map(|s| &s[..s.len().min(60)]),
            meta.file.display()
        );
    }
    assert!(sessions.iter().all(|m| m.created_at.is_some()));
}
