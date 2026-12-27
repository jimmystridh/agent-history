//! The opt-in half of search (ADR 0004): finding a query in Tool call
//! output, which the index leaves out.

use std::ops::Range;

use crate::reader::ConversationMeta;
use crate::search::SearchHit;
use crate::transcript::Transcript;

const LABEL: &str = "Tool output · ";
const BEFORE: usize = 48;
const AFTER: usize = 96;

/// The first Tool call output in `transcript` containing `query`, ignoring
/// case, as a hit with a one-line excerpt around the match.
pub fn hit(meta: &ConversationMeta, transcript: &Transcript, query: &str) -> Option<SearchHit> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    transcript
        .tool_calls()
        .filter_map(|call| call.output.as_deref())
        .find_map(|output| find_ignoring_case(output, query).map(|found| excerpt(output, found)))
        .map(|(snippet, matched)| SearchHit {
            harness: meta.harness,
            id: meta.id.clone(),
            snippet,
            matches: vec![matched],
            found_by: crate::search::FoundBy::Words,
        })
}

fn find_ignoring_case(haystack: &str, needle: &str) -> Option<Range<usize>> {
    if needle.is_ascii() {
        let (hay, pin) = (haystack.as_bytes(), needle.as_bytes());
        return hay
            .windows(pin.len())
            .position(|window| window.eq_ignore_ascii_case(pin))
            .map(|start| start..start + pin.len());
    }
    let needle = needle.to_lowercase();
    haystack.char_indices().find_map(|(start, _)| {
        let rest = &haystack[start..];
        let mut taken = 0;
        let mut lowered = String::new();
        for c in rest.chars() {
            if lowered.len() >= needle.len() {
                break;
            }
            lowered.extend(c.to_lowercase());
            taken += c.len_utf8();
        }
        (lowered == needle).then(|| start..start + taken)
    })
}

/// A single line of `text` around `found`, labelled, with the match's
/// position inside it.
fn excerpt(text: &str, found: Range<usize>) -> (String, Range<usize>) {
    let mut start = found.start.saturating_sub(BEFORE);
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (found.end + AFTER).min(text.len());
    while !text.is_char_boundary(end) {
        end += 1;
    }
    let lead = if start > 0 { "…" } else { "" };
    let tail = if end < text.len() { "…" } else { "" };
    let one_line = |part: &str| part.replace(char::is_whitespace, " ");
    let mut excerpt = format!("{LABEL}{lead}{}", one_line(&text[start..found.start]));
    let matched_from = excerpt.len();
    excerpt += &one_line(&text[found.clone()]);
    let matched = matched_from..excerpt.len();
    excerpt += &one_line(&text[found.end..end]);
    excerpt += tail;
    (excerpt, matched)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_queries_match_any_case() {
        assert_eq!(
            find_ignoring_case("Error: NotFound", "notfound"),
            Some(7..15)
        );
        assert_eq!(find_ignoring_case("nothing here", "zebra"), None);
    }

    #[test]
    fn wide_spaces_do_not_shift_the_match() {
        let text = "a\u{3000}b\u{a0}needle\u{3000}c";
        let (excerpt, matched) = excerpt(text, find_ignoring_case(text, "needle").unwrap());
        assert_eq!(&excerpt[matched], "needle");
        assert!(excerpt.ends_with("a b needle c"));
    }

    #[test]
    fn non_ascii_queries_match_any_case() {
        let text = "Årsredovisning klar";
        let found = find_ignoring_case(text, "årsredovisning").unwrap();
        assert_eq!(&text[found], "Årsredovisning");
    }

    #[test]
    fn excerpts_point_at_the_match_on_one_line() {
        let text = format!(
            "{}\nthe needle is here\n{}",
            "a".repeat(100),
            "b".repeat(200)
        );
        let found = find_ignoring_case(&text, "needle").unwrap();
        let (snippet, matched) = excerpt(&text, found);
        assert_eq!(&snippet[matched], "needle");
        assert!(snippet.starts_with("Tool output · …"));
        assert!(!snippet.contains('\n'));
    }
}
