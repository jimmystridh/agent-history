//! What a session list needs without reading whole Sessions: the title the
//! Harness recorded, the first prompt (from the start of the file) and the
//! time of the last write (from its end). Both reads are bounded, so a list of
//! thousands of long Sessions stays cheap.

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

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SessionPreview {
    /// Claude Code's latest `custom-title`, else its latest `ai-title`. Both
    /// are appended as the Session goes, so a rename shows up at the end.
    pub title: Option<String>,
    pub first_prompt: Option<String>,
    pub last_activity_ms: Option<i64>,
}

impl AgentHistory {
    /// Previews of `sessions`, in order, read on every core.
    pub fn previews(&self, sessions: &[&ConversationMeta]) -> Vec<SessionPreview> {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let chunk = sessions.len().div_ceil(threads).max(1);
        std::thread::scope(|scope| {
            let workers: Vec<_> = sessions
                .chunks(chunk)
                .map(|chunk| {
                    scope.spawn(move || {
                        chunk
                            .iter()
                            .map(|meta| self.preview(meta))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            workers
                .into_iter()
                .flat_map(|worker| worker.join().expect("preview worker"))
                .collect()
        })
    }

    pub fn preview(&self, meta: &ConversationMeta) -> SessionPreview {
        let jsonl = meta.kind == SessionKind::File
            && meta.file.extension().is_some_and(|ext| ext == "jsonl");
        if !jsonl {
            return SessionPreview {
                title: None,
                first_prompt: None,
                last_activity_ms: meta.updated_at.or(meta.created_at),
            };
        }
        let head = read_head(&meta.file, meta.harness);
        let tail = tail_lines(&meta.file);
        let mut titles = head.titles;
        titles.extend(tail.iter().filter_map(title_record));
        let last = |wanted: TitleKind| {
            titles
                .iter()
                .rev()
                .find(|(kind, _)| *kind == wanted)
                .map(|(_, title)| title.clone())
        };
        let last_activity_ms = meta
            .updated_at
            .or_else(|| tail.iter().rev().find_map(line_timestamp))
            .or_else(|| modified_ms(&meta.file))
            .or(meta.created_at);
        SessionPreview {
            title: last(TitleKind::Custom).or_else(|| last(TitleKind::Generated)),
            first_prompt: head.first_prompt,
            last_activity_ms,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TitleKind {
    Custom,
    Generated,
}

#[derive(Default)]
struct Head {
    first_prompt: Option<String>,
    titles: Vec<(TitleKind, String)>,
}

fn read_head(file: &Path, harness: Harness) -> Head {
    let Ok(handle) = File::open(file) else {
        return Head::default();
    };
    let lines: Vec<String> = BufReader::new(handle.take(HEAD_BYTES))
        .split(b'\n')
        .map_while(std::result::Result::ok)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .collect();
    let transcript = match harness {
        Harness::Codex => {
            let mut parser = CodexParser::new();
            lines.iter().for_each(|line| parser.feed(line));
            parser.snapshot()
        }
        _ => {
            let mut parser = ClaudeParser::new(file);
            lines.iter().for_each(|line| parser.feed(line));
            parser.snapshot()
        }
    };
    let titles = match harness {
        Harness::Claude => lines
            .iter()
            .filter(|line| line.contains("-title\""))
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter_map(|value| title_record(&value))
            .collect(),
        _ => Vec::new(),
    };
    Head {
        first_prompt: transcript
            .first_user_text()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string),
        titles,
    }
}

fn title_record(value: &Value) -> Option<(TitleKind, String)> {
    let (kind, field) = match value.get("type")?.as_str()? {
        "custom-title" => (TitleKind::Custom, "customTitle"),
        "ai-title" => (TitleKind::Generated, "aiTitle"),
        _ => return None,
    };
    let title = value.get(field)?.as_str()?.trim();
    (!title.is_empty()).then(|| (kind, title.to_string()))
}

/// The parsed lines of a file's last [`TAIL_BYTES`], without the one the
/// window cuts through.
fn tail_lines(file: &Path) -> Vec<Value> {
    let read = || -> Option<Vec<Value>> {
        let mut handle = File::open(file).ok()?;
        let len = handle.metadata().ok()?.len();
        let start = len.saturating_sub(TAIL_BYTES);
        handle.seek(SeekFrom::Start(start)).ok()?;
        let mut bytes = Vec::with_capacity((len - start) as usize);
        handle.read_to_end(&mut bytes).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        let skip = usize::from(start > 0);
        Some(
            text.lines()
                .skip(skip)
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .collect(),
        )
    };
    read().unwrap_or_default()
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
        let last = tail_lines(&file).iter().rev().find_map(line_timestamp);
        assert_eq!(last, Some(1_772_445_600_000));
    }

    #[test]
    fn a_rename_at_the_end_beats_the_generated_title() {
        let home = tempfile::tempdir().unwrap();
        let roots = crate::HistoryRoots::under_home(home.path());
        let project = roots.claude_projects.join("-repo");
        std::fs::create_dir_all(&project).unwrap();
        let padding = format!(
            "{{\"type\":\"progress\",\"pad\":\"{}\"}}\n",
            "x".repeat(HEAD_BYTES as usize)
        );
        let body = [
            "{\"type\":\"user\",\"uuid\":\"u\",\"timestamp\":\"2026-03-01T10:00:00Z\",\"message\":{\"role\":\"user\",\"content\":\"fix it\"}}\n",
            "{\"type\":\"ai-title\",\"aiTitle\":\"Fix the parser\"}\n",
            &padding,
            "{\"type\":\"custom-title\",\"customTitle\":\"Parser rewrite\"}\n",
        ]
        .concat();
        std::fs::write(project.join("s.jsonl"), body).unwrap();
        let history = AgentHistory::with_roots(roots);
        let meta = &history.list_sessions(None)[0];

        let preview = history.preview(meta);

        assert_eq!(preview.title.as_deref(), Some("Parser rewrite"));
        assert_eq!(preview.first_prompt.as_deref(), Some("fix it"));
    }
}
