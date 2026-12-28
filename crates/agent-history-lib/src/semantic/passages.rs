//! Splits a Session into Passages: the pieces of prose that get embedded.
//!
//! A Passage is one exchange, the user's prompt plus the assistant's reply
//! text, cut into windows short enough for the model. Thinking, Notices and
//! Tool calls are left out: they are noisy for "what was this about", and the
//! keyword index already covers them.

use crate::transcript::{Part, Role, Transcript};

/// Longest Passage, in characters: about the model's 512-token window.
pub const MAX_PASSAGE_CHARS: usize = 1_500;
/// Characters repeated at the start of the next window of a long exchange.
const OVERLAP_CHARS: usize = 200;
/// Passages kept per Session, so a marathon Session can't swamp the index.
pub const MAX_PASSAGES: usize = 400;

/// The Passages of a Session, in order: the title first, then each exchange.
pub fn passages(title: Option<&str>, transcript: &Transcript) -> Vec<String> {
    let mut passages = Vec::new();
    let title = title.map(str::trim).filter(|title| !title.is_empty());
    let first_prompt = transcript.first_user_text().map(str::trim);
    if let Some(title) = title {
        if !first_prompt.is_some_and(|prompt| prompt.starts_with(title)) {
            passages.push(title.to_string());
        }
    }
    for exchange in exchanges(transcript) {
        passages.extend(windows(&exchange));
        if passages.len() >= MAX_PASSAGES {
            passages.truncate(MAX_PASSAGES);
            break;
        }
    }
    passages
}

/// Prompt and reply text of each exchange, joined by a blank line.
fn exchanges(transcript: &Transcript) -> Vec<String> {
    let mut exchanges = Vec::new();
    let mut current = String::new();
    let mut in_reply = false;
    for turn in &transcript.turns {
        if turn.role == Role::User && in_reply {
            exchanges.push(std::mem::take(&mut current));
            in_reply = false;
        }
        for part in &turn.parts {
            let answer_text;
            let text = match part {
                Part::Text { text, .. } => text.trim(),
                Part::Answer {
                    question, answer, ..
                } => {
                    answer_text = format!("{question}\n{answer}");
                    answer_text.trim()
                }
                _ => continue,
            };
            if text.is_empty() {
                continue;
            }
            if !current.is_empty() {
                current.push_str("\n\n");
            }
            current.push_str(text);
            in_reply |= turn.role == Role::Assistant;
        }
    }
    if !current.trim().is_empty() {
        exchanges.push(current);
    }
    exchanges
}

/// Cuts `text` into windows of at most [`MAX_PASSAGE_CHARS`], ending on
/// whitespace where possible, each repeating the last [`OVERLAP_CHARS`] of the
/// one before.
fn windows(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= MAX_PASSAGE_CHARS {
        return vec![text.to_string()];
    }
    let mut windows = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let hard_end = (start + MAX_PASSAGE_CHARS).min(chars.len());
        let end = if hard_end == chars.len() {
            hard_end
        } else {
            let earliest = start + MAX_PASSAGE_CHARS / 2;
            (earliest..hard_end)
                .rev()
                .find(|at| chars[*at].is_whitespace())
                .unwrap_or(hard_end)
        };
        let window: String = chars[start..end].iter().collect();
        let window = window.trim();
        if !window.is_empty() {
            windows.push(window.to_string());
        }
        if end == chars.len() {
            break;
        }
        start = (end.saturating_sub(OVERLAP_CHARS)).max(start + 1);
    }
    windows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::{ToolCall, TranscriptBuilder, TurnMeta};
    use serde_json::json;

    fn text(text: &str) -> Part {
        Part::Text {
            key: text.chars().take(8).collect(),
            text: text.into(),
        }
    }

    fn transcript(turns: &[(Role, Vec<Part>)]) -> Transcript {
        let mut builder = TranscriptBuilder::new();
        for (at, (role, parts)) in turns.iter().enumerate() {
            for part in parts {
                builder.push(&format!("t{at}"), *role, TurnMeta::default(), part.clone());
            }
        }
        builder.finish()
    }

    #[test]
    fn each_exchange_joins_prompt_and_reply_text_only() {
        let transcript = transcript(&[
            (Role::User, vec![text("Fix the flaky test")]),
            (
                Role::Assistant,
                vec![
                    Part::Thinking {
                        key: "th".into(),
                        text: "hmm".into(),
                    },
                    Part::ToolCall(ToolCall::new(
                        "c1",
                        "Bash",
                        json!({"command": "cargo test"}),
                    )),
                    text("It was a race in the watcher."),
                ],
            ),
            (Role::User, vec![text("Thanks, commit it")]),
            (Role::Assistant, vec![text("Committed.")]),
        ]);

        assert_eq!(
            passages(Some("Flaky watcher test"), &transcript),
            vec![
                "Flaky watcher test",
                "Fix the flaky test\n\nIt was a race in the watcher.",
                "Thanks, commit it\n\nCommitted.",
            ]
        );
    }

    #[test]
    fn a_title_that_is_just_the_first_prompt_is_not_repeated() {
        let transcript = transcript(&[(Role::User, vec![text("Fix the flaky test please")])]);

        assert_eq!(
            passages(Some("Fix the flaky test"), &transcript),
            vec!["Fix the flaky test please"]
        );
    }

    #[test]
    fn long_exchanges_are_cut_into_overlapping_windows_on_whitespace() {
        let reply = "ord ".repeat(1_000);
        let transcript = transcript(&[
            (Role::User, vec![text("Förklara")]),
            (Role::Assistant, vec![text(&reply)]),
        ]);

        let passages = passages(None, &transcript);

        assert!(passages.len() >= 3, "4 000 characters need several windows");
        assert!(passages
            .iter()
            .all(|passage| passage.chars().count() <= MAX_PASSAGE_CHARS));
        assert!(passages[1..]
            .iter()
            .all(|passage| passage.starts_with("ord")));
        assert!(passages[0].starts_with("Förklara"));
    }

    #[test]
    fn a_session_keeps_at_most_max_passages() {
        let turns: Vec<(Role, Vec<Part>)> = (0..MAX_PASSAGES + 50)
            .flat_map(|at| {
                [
                    (Role::User, vec![text(&format!("question {at}"))]),
                    (Role::Assistant, vec![text("answer")]),
                ]
            })
            .collect();

        assert_eq!(passages(None, &transcript(&turns)).len(), MAX_PASSAGES);
    }
}
