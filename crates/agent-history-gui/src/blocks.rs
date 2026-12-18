//! How a Transcript reads on screen: a list of blocks, each one row of the
//! transcript view.
//!
//! Runs of reads, searches, commands and other calls between two pieces of
//! prose fold into one Step group; edits and sub-agents always stand alone.
//! Block keys come from the Parts' own keys, and a Step group is keyed by its
//! first call, so a live Session growing by one call updates the group in
//! place instead of rebuilding the rows around it.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use agent_history_lib::{Part, Role, ToolCall, ToolKind, ToolStatus, Transcript};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub key: String,
    pub turn: usize,
    pub kind: BlockKind,
    /// Changes whenever what the block shows changes; rows are rebuilt only then.
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    /// A user Turn, its text joined.
    User,
    Prose(usize),
    Thinking(usize),
    Notice(usize),
    /// Part indices of the folded Tool calls.
    Steps(Vec<usize>),
    Edit(usize),
    SubAgent(usize),
}

pub fn blocks(transcript: &Transcript) -> Vec<Block> {
    let mut out = Vec::new();
    for (turn_index, turn) in transcript.turns.iter().enumerate() {
        if turn.role == Role::User {
            let mut hasher = DefaultHasher::new();
            for part in &turn.parts {
                part_revision(part, &mut hasher);
            }
            out.push(Block {
                key: format!("turn/{}", turn.key),
                turn: turn_index,
                kind: BlockKind::User,
                revision: hasher.finish(),
            });
            continue;
        }
        let mut steps: Vec<usize> = Vec::new();
        let flush = |steps: &mut Vec<usize>, out: &mut Vec<Block>| {
            if steps.is_empty() {
                return;
            }
            let mut hasher = DefaultHasher::new();
            for index in steps.iter() {
                part_revision(&turn.parts[*index], &mut hasher);
            }
            out.push(Block {
                key: format!("steps/{}", turn.parts[steps[0]].key()),
                turn: turn_index,
                kind: BlockKind::Steps(std::mem::take(steps)),
                revision: hasher.finish(),
            });
        };
        for (index, part) in turn.parts.iter().enumerate() {
            let kind = match part {
                Part::ToolCall(call) if folds(call) => {
                    steps.push(index);
                    continue;
                }
                Part::ToolCall(call) if call.kind == ToolKind::SubAgent => {
                    BlockKind::SubAgent(index)
                }
                Part::ToolCall(_) => BlockKind::Edit(index),
                Part::Text { .. } => BlockKind::Prose(index),
                Part::Thinking { .. } => BlockKind::Thinking(index),
                Part::Notice { .. } => BlockKind::Notice(index),
            };
            flush(&mut steps, &mut out);
            let mut hasher = DefaultHasher::new();
            part_revision(part, &mut hasher);
            out.push(Block {
                key: format!("part/{}", part.key()),
                turn: turn_index,
                kind,
                revision: hasher.finish(),
            });
        }
        flush(&mut steps, &mut out);
        if !turn.usage_records.is_empty() {
            if let Some(block) = out.last_mut().filter(|block| block.turn == turn_index) {
                let mut hasher = DefaultHasher::new();
                block.revision.hash(&mut hasher);
                for record in &turn.usage_records {
                    record.hash(&mut hasher);
                }
                block.revision = hasher.finish();
            }
        }
    }
    out
}

/// Edits are what people look for in an old Session, so they never fold.
fn folds(call: &ToolCall) -> bool {
    !matches!(call.kind, ToolKind::Edit | ToolKind::SubAgent)
}

fn part_revision(part: &Part, hasher: &mut DefaultHasher) {
    match part {
        Part::Text { text, .. } | Part::Thinking { text, .. } | Part::Notice { text, .. } => {
            text.hash(hasher)
        }
        Part::ToolCall(call) => {
            call.key.hash(hasher);
            call.target.hash(hasher);
            call.status.hash(hasher);
            call.duration_ms.hash(hasher);
            call.output.as_ref().map(String::len).hash(hasher);
            call.edits.len().hash(hasher);
        }
    }
}

/// "Read 6 files · searched 3 times · ran 2 commands".
pub fn steps_summary(calls: &[&ToolCall]) -> String {
    let count = |kind: ToolKind| calls.iter().filter(|call| call.kind == kind).count();
    let plural = |n: usize, one: &str, many: &str| {
        if n == 1 {
            one.to_string()
        } else {
            many.to_string()
        }
    };
    let mut pieces = Vec::new();
    let reads = count(ToolKind::Read);
    if reads > 0 {
        pieces.push(format!("read {reads} {}", plural(reads, "file", "files")));
    }
    let searches = count(ToolKind::Search);
    if searches > 0 {
        pieces.push(format!(
            "searched {searches} {}",
            plural(searches, "time", "times")
        ));
    }
    let commands = count(ToolKind::Command);
    if commands > 0 {
        pieces.push(format!(
            "ran {commands} {}",
            plural(commands, "command", "commands")
        ));
    }
    let others = calls.len() - reads - searches - commands;
    if others > 0 {
        pieces.push(format!("used {others} {}", plural(others, "tool", "tools")));
    }
    let mut summary = pieces.join(" · ");
    if let Some(first) = summary.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    summary
}

/// The status a Step group shows: running if any call runs, failed if any failed.
pub fn steps_status(calls: &[&ToolCall]) -> ToolStatus {
    if calls.iter().any(|call| call.status == ToolStatus::Running) {
        ToolStatus::Running
    } else if calls.iter().any(|call| call.status == ToolStatus::Failed) {
        ToolStatus::Failed
    } else {
        ToolStatus::Succeeded
    }
}

/// The verb a lone Tool call row starts with.
pub fn tool_verb(call: &ToolCall) -> &'static str {
    match (call.kind, call.status) {
        (ToolKind::Read, ToolStatus::Running) => "Reading",
        (ToolKind::Read, _) => "Read",
        (ToolKind::Search, ToolStatus::Running) => "Searching",
        (ToolKind::Search, _) => "Searched",
        (ToolKind::Command, ToolStatus::Running) => "Running",
        (ToolKind::Command, _) => "Ran",
        (ToolKind::Edit, ToolStatus::Running) => "Editing",
        (ToolKind::Edit, _) => "Edited",
        (ToolKind::SubAgent, ToolStatus::Running) => "Delegating",
        (ToolKind::SubAgent, _) => "Delegated",
        (ToolKind::Other, _) => "Used",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_history_lib::{EditChange, FileEdit, Turn};
    use serde_json::json;

    fn call(key: &str, kind: ToolKind) -> Part {
        let mut call = ToolCall::new(key, "Tool", json!({})).with_kind(kind);
        if kind == ToolKind::Edit {
            call.edits.push(FileEdit {
                path: "a.rs".into(),
                change: EditChange::Replace {
                    old: "a\n".into(),
                    new: "b\nc\n".into(),
                },
            });
        }
        Part::ToolCall(call)
    }

    fn text(key: &str) -> Part {
        Part::Text {
            key: key.into(),
            text: format!("text {key}"),
        }
    }

    fn transcript(parts: Vec<Part>) -> Transcript {
        Transcript {
            turns: vec![
                Turn {
                    key: "u".into(),
                    role: Role::User,
                    model: None,
                    timestamp_ms: None,
                    parts: vec![text("q")],
                    usage_records: Vec::new(),
                },
                Turn {
                    key: "a".into(),
                    role: Role::Assistant,
                    model: None,
                    timestamp_ms: None,
                    parts,
                    usage_records: Vec::new(),
                },
            ],
            usage: None,
            usage_records: Vec::new(),
        }
    }

    #[test]
    fn runs_of_calls_fold_and_edits_stand_alone() {
        let t = transcript(vec![
            text("t1"),
            call("c1", ToolKind::Read),
            call("c2", ToolKind::Search),
            call("e1", ToolKind::Edit),
            call("c3", ToolKind::Command),
            text("t2"),
        ]);
        let kinds: Vec<BlockKind> = blocks(&t).into_iter().map(|b| b.kind).collect();
        assert_eq!(
            kinds,
            vec![
                BlockKind::User,
                BlockKind::Prose(0),
                BlockKind::Steps(vec![1, 2]),
                BlockKind::Edit(3),
                BlockKind::Steps(vec![4]),
                BlockKind::Prose(5),
            ]
        );
    }

    #[test]
    fn a_growing_step_group_keeps_its_key_and_changes_revision() {
        let before = blocks(&transcript(vec![call("c1", ToolKind::Read)]));
        let after = blocks(&transcript(vec![
            call("c1", ToolKind::Read),
            call("c2", ToolKind::Command),
        ]));
        assert_eq!(before[1].key, after[1].key);
        assert_ne!(before[1].revision, after[1].revision);
        assert_eq!(before[0], after[0], "the user turn is untouched");
    }

    #[test]
    fn summary_counts_by_tool_kind() {
        let parts = [
            call("a", ToolKind::Read),
            call("b", ToolKind::Read),
            call("c", ToolKind::Search),
            call("d", ToolKind::Command),
            call("e", ToolKind::Other),
        ];
        let calls: Vec<&ToolCall> = parts
            .iter()
            .filter_map(|part| match part {
                Part::ToolCall(call) => Some(call),
                _ => None,
            })
            .collect();
        assert_eq!(
            steps_summary(&calls),
            "Read 2 files · searched 1 time · ran 1 command · used 1 tool"
        );
        let Part::ToolCall(edit) = call("e", ToolKind::Edit) else {
            unreachable!()
        };
        assert_eq!(edit.diff_stats(), (2, 1));
    }
}
