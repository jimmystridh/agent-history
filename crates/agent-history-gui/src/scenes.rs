//! Named states for `--snap --scene NAME --demo`: the golden screenshots.

use agent_history_lib::semantic::{self, Meaning, SearchMode, SemanticIndex, WordHashEmbedder};
use agent_history_lib::{SearchIndex, SessionScope};

use crate::blocks::BlockKind;
use crate::catalog::{RecentOrder, SidebarMode};
use crate::semantic::SemanticView;
use crate::state::{App, ChildState, IndexStatus};

type Scene = (&'static str, fn(&mut App));

pub const SCENES: &[Scene] = &[
    ("split", |s| {
        open(s, "Retry billing client");
        s.keep_tab();
        let other = s
            .catalog
            .entries()
            .find(|e| e.title.contains("Fix flaky webhook"))
            .unwrap()
            .key();
        s.compare_with(other);
        open(s, "Fix flaky webhook");
    }),
    ("visual-reply", visual_reply),
    ("project-picker", |s| {
        if let Some(entry) = s.selected_entry() {
            let path = entry.project_key().into_owned();
            s.pinned_projects.insert(path);
        }
        let mut edit = rune::TextEdit::new("");
        edit.focused = true;
        s.project_picker = Some(crate::state::ProjectPicker { edit, selected: 0 });
    }),
    ("projects", |_| {}),
    ("recent", |s| s.set_mode(SidebarMode::ByDate)),
    ("recent-created", |s| {
        s.set_mode(SidebarMode::ByDate);
        s.set_recent_order(RecentOrder::Created);
    }),
    ("transcript", |s| open(s, "Retry billing client")),
    ("steps", steps),
    ("subagent", subagent),
    ("codex", |s| open(s, "Fix flaky webhook")),
    ("antigravity", |s| open(s, "Fix flaky retry test")),
    ("palette", palette),
    ("settings", |s| {
        semantic_demo(s);
        s.open_settings();
    }),
    ("shortcuts", |s| {
        open(s, "Retry billing client");
        s.dialog = Some(crate::state::Dialog::Shortcuts);
    }),
    ("archive", archive),
    ("find", find),
    ("starred", starred),
    ("labels", |s| {
        label_demo(s);
        open(s, "Fix flaky webhook");
    }),
    ("label-filter", |s| {
        label_demo(s);
        s.toggle_label_filter("bug");
        open(s, "Retry billing client");
    }),
    ("label-picker", |s| {
        label_demo(s);
        open(s, "Fix flaky webhook");
        if let Some(key) = s.selected.clone() {
            s.open_label_picker(&key);
        }
    }),
    ("label-settings", |s| {
        label_demo(s);
        s.open_settings();
    }),
    ("semantic-offer", |s| {
        s.semantic = SemanticView::Off;
        s.semantic_prompt = true;
    }),
    ("semantic-search", semantic_search),
    ("similar", similar),
    ("label-search", |s| {
        label_demo(s);
        s.open_palette();
        if let Some(palette) = &mut s.palette {
            palette.edit = rune::TextEdit::new("label:bug retry label:f");
            palette.edit.focused = true;
        }
        s.update_palette();
    }),
];

/// Labels on a few Sessions, as someone using them would have.
fn visual_reply(s: &mut App) {
    use agent_history_lib::{Part, Role, Transcript, Turn};
    open(s, "Fix flaky webhook");
    let Some(open) = s.open.as_mut() else {
        return;
    };
    let mut t = Transcript::default();
    for (role, body) in [
        (
            Role::User,
            "Show me the delivery path and compare test durations.",
        ),
        (
            Role::Assistant,
            r#"Each event is verified before it reaches the queue.

```mermaid
flowchart LR
Webhook --> Verify --> Queue --> Deliver
```

```visual
{"title":"Test duration · milliseconds","bars":[["Before",840],["Fixed clock",260],["Parallel",145]]}
```

The fixed clock removed the longest wait."#,
        ),
    ] {
        let key = format!("visual-{role:?}");
        t.turns.push(Turn {
            key: key.clone(),
            role,
            timestamp_ms: Some(crate::DEMO_NOW_MS),
            model: None,
            parts: vec![Part::Text {
                key,
                text: body.to_string(),
            }],
        });
    }
    open.generation = 0;
    open.blocks = crate::blocks::blocks(&t);
    open.transcript = Some(std::sync::Arc::new(t));
}

fn label_demo(s: &mut App) {
    let labelled = [
        ("Fix flaky webhook", &["bug", "ci"][..]),
        ("Retry billing client", &["bug", "follow-up"][..]),
        ("Fix flaky retry test", &["ci"][..]),
        ("Document the public API", &["docs"][..]),
        ("Typed routes migration", &["refactor", "follow-up"][..]),
    ];
    for (needle, names) in labelled {
        let key = s
            .catalog
            .entries()
            .find(|entry| entry.title.contains(needle))
            .map(|entry| entry.key());
        if let Some(key) = key {
            for name in names {
                s.set_label(&key, name, true);
            }
        }
    }
}

/// Two Sessions starred, the second one open.
fn starred(s: &mut App) {
    for needle in ["Retry billing client", "Fix flaky webhook"] {
        let key = s
            .catalog
            .entries()
            .find(|entry| entry.title.contains(needle))
            .map(|entry| entry.key());
        if let Some(key) = key {
            s.toggle_star(&key);
        }
    }
    open(s, "Fix flaky webhook");
}

/// Selects the first Session whose title contains `needle` and reads its
/// Transcript on this thread.
pub fn open(s: &mut App, needle: &str) {
    let Some(key) = s
        .catalog
        .entries()
        .find(|entry| entry.title.contains(needle))
        .map(|entry| entry.key())
    else {
        return;
    };
    s.select(key);
    let history = s.workers.history.clone();
    if let Some(open) = &mut s.open {
        if let Ok(transcript) = history.get_transcript_for(&open.meta.locator()) {
            open.blocks = crate::blocks::blocks(&transcript);
            open.transcript = Some(std::sync::Arc::new(transcript));
        }
    }
}

fn expand_first(
    s: &mut App,
    matches: impl Fn(&BlockKind) -> bool,
) -> Option<(String, usize, usize)> {
    let open = s.open.as_ref()?;
    let block = open.blocks.iter().find(|block| matches(&block.kind))?;
    let index = match block.kind {
        BlockKind::SubAgent(index) | BlockKind::Edit(index) => index,
        _ => 0,
    };
    let found = (block.key.clone(), block.turn, index);
    s.toggle_block(&found.0);
    Some(found)
}

fn steps(s: &mut App) {
    open(s, "Retry billing client");
    expand_first(
        s,
        |kind| matches!(kind, BlockKind::Steps(calls) if calls.len() > 1),
    );
}

fn subagent(s: &mut App) {
    open(s, "Retry billing client");
    let Some((_, turn, index)) = expand_first(s, |kind| matches!(kind, BlockKind::SubAgent(_)))
    else {
        return;
    };
    let history = s.workers.history.clone();
    let Some(open) = &mut s.open else { return };
    let call = open
        .transcript
        .as_ref()
        .and_then(|t| t.turns[turn].parts[index].as_tool_call())
        .cloned();
    if let Some(call) = call {
        let state = call
            .child
            .as_ref()
            .and_then(|child| history.child_locator(&open.meta, child))
            .and_then(|locator| history.get_transcript_for(&locator).ok())
            .map(|transcript| ChildState::Loaded(std::sync::Arc::new(transcript)))
            .unwrap_or(ChildState::Failed("Sub-agent not found".into()));
        open.children.insert(call.key.clone(), state);
    }
}

fn palette(s: &mut App) {
    s.open_palette();
    if let Some(palette) = &mut s.palette {
        palette.edit = rune::TextEdit::new("signature");
        palette.edit.focused = true;
    }
    s.update_palette();
    let history = s.workers.history.clone();
    let Ok(index) = SearchIndex::open_for(&history) else {
        return;
    };
    let mut sessions = history.list_sessions(None);
    sessions.extend(history.list_archived_sessions(None));
    if index.sync(&history, &sessions, |_| {}).is_ok() {
        s.index = IndexStatus::Ready;
        if let Ok(hits) = index.search("signature", 20) {
            s.apply_search_results("signature".into(), hits);
        }
    }
}

fn archive(s: &mut App) {
    s.set_scope(SessionScope::Archive);
    s.load_now();
}

fn find(s: &mut App) {
    open(s, "Retry billing client");
    s.open_find();
    if let Some(find) = &mut s.find {
        find.edit = rune::TextEdit::new("backoff");
    }
    s.refresh_find();
}

/// The demo history embedded with the stand-in model, as if semantic search
/// had been on for a while.
fn semantic_demo(s: &mut App) -> Option<SemanticIndex> {
    let history = s.workers.history.clone();
    let index = s.semantic_search.open_index().ok()?;
    let mut sessions = history.list_sessions(None);
    sessions.extend(history.list_archived_sessions(None));
    index
        .sync(
            &history,
            &sessions,
            &mut WordHashEmbedder,
            |_| {},
            &Default::default(),
        )
        .ok()?;
    s.semantic = SemanticView::Ready {
        sessions: index.stats().ok()?.sessions,
    };
    Some(index)
}

/// A search whose words only some sessions have all of: the rest are found
/// by meaning and tagged Similar.
fn semantic_search(s: &mut App) {
    const QUERY: &str = "flaky test";
    let Some(semantic_index) = semantic_demo(s) else {
        return;
    };
    s.open_palette();
    if let Some(palette) = &mut s.palette {
        palette.edit = rune::TextEdit::new(QUERY);
        palette.edit.focused = true;
    }
    s.update_palette();
    let history = s.workers.history.clone();
    let Ok(words) = SearchIndex::open_for(&history) else {
        return;
    };
    let mut sessions = history.list_sessions(None);
    sessions.extend(history.list_archived_sessions(None));
    if words.sync(&history, &sessions, |_| {}).is_err() {
        return;
    }
    s.index = IndexStatus::Ready;
    let meaning = Meaning {
        index: &semantic_index,
        embedder: &mut WordHashEmbedder,
    };
    if let Ok(hits) =
        semantic::hybrid::search(&words, Some(meaning), QUERY, SearchMode::Both, 20, None)
    {
        s.apply_search_results(QUERY.into(), hits);
    }
}

/// "Find similar sessions" on an open session.
fn similar(s: &mut App) {
    let Some(index) = semantic_demo(s) else {
        return;
    };
    open(s, "Fix flaky webhook");
    let Some(key) = s.selected.clone() else {
        return;
    };
    s.find_similar(&key);
    if let Ok(hits) = index.similar(key.harness, &key.id, 20) {
        s.apply_similar_results(key, semantic::hybrid::meaning_hits(hits));
    }
}
