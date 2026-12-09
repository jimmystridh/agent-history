//! What a session list needs without reading whole Sessions: the first
//! prompt (from the start of the file) and the time of the last write (from
//! its end). Both reads are bounded, so a list of thousands of long Sessions
//! stays cheap.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde_json::Value;

use crate::claude_parse::ClaudeParser;
use crate::codex_parse::CodexParser;
use crate::harness::Harness;
use crate::reader::{line_timestamp, ConversationMeta};
use crate::session::SessionKind;
use crate::unified::AgentHistory;

/// The first prompt is looked for in at most this much of a file.
const HEAD_BYTES: u64 = 96 * 1024;
/// The last timestamp is looked for in at most this much of a file's end.
const TAIL_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionPreview {
    pub first_prompt: Option<String>,
    pub last_activity_ms: Option<i64>,
}

impl AgentHistory {
    pub fn preview(&self, meta: &ConversationMeta) -> SessionPreview {
        let jsonl = meta.kind == SessionKind::File
            && meta.file.extension().is_some_and(|ext| ext == "jsonl");
        if !jsonl {
            return SessionPreview {
                first_prompt: None,
                last_activity_ms: meta.updated_at.or(meta.created_at),
            };
        }
        let first_prompt = if meta.title().is_some() {
            None
        } else {
            first_prompt(&meta.file, meta.harness)
        };
        let last_activity_ms = meta
            .updated_at
            .or_else(|| last_timestamp(&meta.file))
            .or_else(|| modified_ms(&meta.file))
            .or(meta.created_at);
        SessionPreview {
            first_prompt,
            last_activity_ms,
        }
    }
}

fn first_prompt(file: &Path, harness: Harness) -> Option<String> {
    let reader = BufReader::new(File::open(file).ok()?.take(HEAD_BYTES));
    let lines = reader
        .split(b'\n')
        .map_while(std::result::Result::ok)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let transcript = match harness {
        Harness::Codex => {
            let mut parser = CodexParser::new();
            lines.for_each(|line| parser.feed(&line));
            parser.snapshot()
        }
        _ => {
            let mut parser = ClaudeParser::new(file);
            lines.for_each(|line| parser.feed(&line));
            parser.snapshot()
        }
    };
    transcript
        .first_user_text()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn last_timestamp(file: &Path) -> Option<i64> {
    let mut handle = File::open(file).ok()?;
    let len = handle.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    handle.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::with_capacity((len - start) as usize);
    handle.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    lines
        .iter()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find_map(|value| line_timestamp(&value))
}

fn modified_ms(path: &Path) -> Option<i64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let since_epoch = modified.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(since_epoch.as_millis()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::build_fixture_home;

    const NOW: i64 = 1_773_327_600_000;

    #[test]
    fn previews_read_first_prompts_and_last_writes_of_fixture_sessions() {
        let home = tempfile::tempdir().unwrap();
        let roots = build_fixture_home(home.path(), NOW).unwrap();
        let history = AgentHistory::with_roots(roots);
        let sessions = history.list_sessions(None);
        for meta in &sessions {
            let preview = history.preview(meta);
            let activity = preview
                .last_activity_ms
                .expect("every session has an activity time");
            assert!(
                activity <= NOW,
                "{} reads activity from its lines, not the file's mtime",
                meta.id
            );
            if meta.title().is_none() && meta.kind == SessionKind::File {
                assert!(
                    preview.first_prompt.is_some(),
                    "{} has a first prompt",
                    meta.id
                );
            }
        }
    }

    #[test]
    fn the_last_timestamp_ignores_a_line_cut_by_the_tail_window() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let padding = "x".repeat(TAIL_BYTES as usize);
        let body = format!(
            "{{\"timestamp\":\"2026-03-01T10:00:00Z\",\"pad\":\"{padding}\"}}\n{{\"timestamp\":\"2026-03-02T10:00:00Z\"}}\n"
        );
        std::fs::write(&file, body).unwrap();
        assert_eq!(last_timestamp(&file), Some(1_772_445_600_000));
    }
}
