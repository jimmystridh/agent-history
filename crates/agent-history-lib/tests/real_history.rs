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
    let first_archived = archived.first().expect("at least one archived thread");
    let transcript = history
        .get_transcript_for(&first_archived.locator())
        .expect("archived transcript");
    println!(
        "archived {} turns={}",
        first_archived.file.display(),
        transcript.turns.len()
    );
}
