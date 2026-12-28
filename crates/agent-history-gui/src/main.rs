//! `agent-history-desktop`: a desktop browser for local agent Sessions.
//!
//! `--demo` opens a generated fixture history instead of yours, at a fixed
//! clock, which is what the golden snapshots render.

mod actions;
mod blocks;
mod catalog;
mod labeling;
mod links;
mod scenes;
mod semantic;
mod shortcuts;
mod state;
mod view;
mod visual;
mod workers;

use std::time::Duration;

use agent_history_lib::fixtures::build_fixture_home;
use agent_history_lib::HistoryRoots;
use rune::{AppSpec, Chrome, Key, KeyEvent, Tx};

use crate::state::App;

/// 2026-03-12 15:00 UTC: the demo's "now", so relative times never drift.
pub const DEMO_NOW_MS: i64 = 1_773_327_600_000;

fn is_demo() -> bool {
    rune::extra_args().iter().any(|arg| arg == "--demo") || std::env::var_os("AH_DEMO").is_some()
}

/// Headless tooling runs render once from synchronously loaded data.
fn is_headless_tooling() -> bool {
    std::env::args().any(|arg| {
        matches!(
            arg.as_str(),
            "--snap" | "--tree" | "--script" | "--list-scenes"
        )
    })
}

fn init() -> App {
    if is_demo() {
        demo_app(!is_headless_tooling())
    } else if is_headless_tooling() {
        let mut app = App::new(HistoryRoots::discover(), None, None, false);
        app.workers.follow = false;
        app.load_now();
        app
    } else {
        App::new(HistoryRoots::discover(), None, None, true)
    }
}

pub fn demo_app(background: bool) -> App {
    let temp = std::env::temp_dir();
    let dir = tempfile::tempdir_in(temp.canonicalize().unwrap_or(temp)).expect("create demo home");
    let roots = build_fixture_home(dir.path(), DEMO_NOW_MS).expect("build demo history");
    let mut app = App::new(roots, Some(dir), Some(DEMO_NOW_MS), background);
    app.load_now();
    app
}

fn setup(s: &mut App, waker: rune::Waker) {
    s.workers.set_waker(waker);
}

fn poll(s: &mut App, clock: f64, tx: &mut Tx) -> bool {
    let changed = s.drain();
    let ticked = s.tick(clock);
    if s.catalog.needs_resort() || !s.toasts.is_empty() {
        tx.wake_after(Duration::from_millis(500));
    }
    changed || ticked
}

fn on_key(s: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if rune_kit::shell::is_sidebar_toggle(event) {
        s.sidebar.toggle();
        return true;
    }
    if s.project_picker.is_some() {
        return false;
    }
    let command = shortcuts::command_for(event);
    if let Some(command) = command.filter(|&command| shortcuts::works_anywhere(command)) {
        return shortcuts::run(s, command, tx);
    }
    if tx.text_focused() || s.palette.is_some() || s.dialog.is_some() || s.label_picker.is_some() {
        return false;
    }
    if let Some(index) = shortcuts::tab_number(event).filter(|i| *i < s.tabs.len()) {
        s.switch_tab(index, tx);
        return true;
    }
    if let Some(command) = command {
        return shortcuts::run(s, command, tx);
    }
    let forward = match &event.key {
        Key::Down => true,
        Key::Up => false,
        Key::Text(text) if text == "j" && !event.mods.cmd => true,
        Key::Text(text) if text == "k" && !event.mods.cmd => false,
        _ => return false,
    };
    s.touch_sidebar(tx.t());
    if let Some(key) = s.select_neighbour(forward) {
        tx.scroll_into_view(key.row_key());
    }
    true
}

fn spec(init: fn() -> App) -> AppSpec<App> {
    AppSpec {
        min_size: Some((720.0, 480.0)),
        scenes: scenes::SCENES,
        fonts: rune_theme_opencode::FONTS,
        families: rune_theme_opencode::FAMILIES,
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("Agent History", (1280.0, 820.0), init, view::view)
    }
}

/// A bundled app gets its icon from `Agent History.app`; `cargo run` would
/// otherwise show the generic executable icon in the Dock.
fn show_icon_when_unbundled() {
    let bundled = std::env::current_exe()
        .is_ok_and(|exe| exe.to_string_lossy().contains(".app/Contents/MacOS/"));
    if !bundled {
        let _ = rune::set_app_icon(include_bytes!("../assets/AppIcon.icns").as_slice());
    }
}

fn main() {
    show_icon_when_unbundled();
    let chrome = Chrome {
        full_size_content: true,
        traffic_lights: Some((16.0, 25.0)),
        drag_regions: true,
    };
    rune::App::new(spec(init)).chrome(chrome).run();
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::time::{Duration, Instant};

    use serde_json::json;

    use super::*;

    fn retry_session() -> App {
        let mut app = demo_app(false);
        scenes::open(&mut app, "Retry billing client");
        app
    }

    fn frames(rt: &mut rune::Runtime<App>, count: usize) {
        for _ in 0..count {
            rt.frame(1.0 / 60.0);
        }
    }

    fn block_keys(app: &App) -> Vec<String> {
        app.open
            .as_ref()
            .map(|open| open.blocks.iter().map(|b| b.key.clone()).collect())
            .unwrap_or_default()
    }

    fn append_reply(app: &App, text: &str) {
        let open = app.open.as_ref().expect("a session is open");
        let line = json!({
            "type": "assistant",
            "uuid": format!("live-{text}"),
            "sessionId": open.meta.id,
            "timestamp": "2026-03-12T14:59:00Z",
            "message": {"id": format!("msg-live-{text}"), "role": "assistant", "content": [{"type": "text", "text": text}]},
        });
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&open.meta.file)
            .unwrap();
        writeln!(file, "{line}").unwrap();
    }

    /// Waits for the tail worker to deliver the append, as `poll` would apply it.
    fn wait_for_blocks(rt: &mut rune::Runtime<App>, more_than: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while rt.state.open.as_ref().map_or(0, |open| open.blocks.len()) <= more_than {
            assert!(
                Instant::now() < deadline,
                "the tail worker never delivered the append"
            );
            std::thread::sleep(Duration::from_millis(50));
            rt.update(|s, _| {
                s.drain();
            });
        }
        frames(rt, 40);
    }

    #[test]
    fn an_unfocused_pane_keeps_following_its_own_transcript() {
        let mut rt = rune::App::new(spec(retry_session))
            .headless_runtime((1280., 820.), rune::Env::new(true, 1.));
        let before = block_keys(&rt.state).len();
        let left = rt.state.selected.clone().unwrap();
        let right = rt
            .state
            .catalog
            .entries()
            .find(|e| e.title.contains("Fix flaky webhook"))
            .unwrap()
            .key();
        rt.state.compare_with(right.clone());
        scenes::open(&mut rt.state, "Fix flaky webhook");
        frames(&mut rt, 30);
        for key in [&left, &right] {
            assert!(rt
                .scroll_offset_f64(&format!("transcript-scroll/{}", key.row_key()))
                .is_some());
        }
        rt.state.focus_other();
        append_reply(&rt.state, "Left only");
        rt.state.focus_other();
        let deadline = Instant::now() + Duration::from_secs(8);
        while rt.state.pane(false).unwrap().blocks.len() <= before {
            assert!(Instant::now() < deadline, "no append in left pane");
            std::thread::sleep(Duration::from_millis(50));
            rt.state.drain();
        }
        let last = |second| {
            rt.state
                .pane(second)
                .unwrap()
                .transcript
                .as_ref()
                .unwrap()
                .last_assistant_text()
        };
        assert_eq!(last(false), Some("Left only"));
        assert_ne!(last(true), Some("Left only"));
        assert_eq!(rt.state.selected, Some(right));
    }

    #[test]
    fn a_live_append_adds_rows_without_moving_the_ones_being_read() {
        let mut rt = rune::App::new(spec(retry_session))
            .headless_runtime((1280.0, 820.0), rune::Env::new(true, 1.0));
        frames(&mut rt, 40);
        let scroll = format!(
            "transcript-scroll/{}",
            rt.state.open.as_ref().unwrap().key.row_key()
        );
        assert_eq!(
            rt.scroll_at_bottom(&scroll),
            Some(true),
            "a session opens at its latest turn"
        );

        rt.scroll_to_top();
        frames(&mut rt, 90);
        let before = block_keys(&rt.state);
        let top = before[0].clone();
        let offset = rt.scroll_offset_f64(&scroll).unwrap();
        assert!(
            rt.scroll_max_f64(&scroll).unwrap().1 > 100.0,
            "the transcript is taller than the window"
        );
        assert_eq!(
            rt.scroll_at_bottom(&scroll),
            Some(false),
            "the reader scrolled up"
        );
        let top_at = rt.presented(&top).expect("the first row is on screen").0;

        append_reply(&rt.state, "Follow-up one");
        wait_for_blocks(&mut rt, before.len());

        let after = block_keys(&rt.state);
        assert_eq!(
            &after[..before.len()],
            &before[..],
            "existing rows keep their keys"
        );
        assert_eq!(after.len(), before.len() + 1);
        assert_eq!(
            rt.scroll_offset_f64(&scroll).unwrap(),
            offset,
            "the reader's position holds"
        );
        assert_eq!(
            rt.presented(&top).unwrap().0,
            top_at,
            "the row being read does not move"
        );
    }

    fn palette_hits_for(query: &str, tool_output: bool) -> Vec<(String, Option<String>)> {
        let mut rt = rune::App::new(spec(|| demo_app(false)))
            .headless_runtime((1280.0, 820.0), rune::Env::new(true, 1.0));
        let query = query.to_string();
        rt.update(move |s, _| {
            s.workers.spawn_search();
            s.search_tool_output = tool_output;
            s.open_palette();
            s.palette.as_mut().unwrap().edit = rune::TextEdit::new(query);
            s.update_palette();
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            rt.update(|s, _| {
                s.drain();
            });
            let palette = rt.state.palette.as_ref().unwrap();
            let finished = match palette.scanned {
                Some((scanned, total)) => scanned == total,
                None => !tool_output && palette.answered == palette.edit.text,
            };
            if finished {
                break;
            }
            assert!(Instant::now() < deadline, "the search never finished");
            std::thread::sleep(Duration::from_millis(20));
        }
        let app = &rt.state;
        app.palette
            .as_ref()
            .unwrap()
            .hits
            .iter()
            .map(|hit| {
                (
                    app.catalog.get(&hit.key).unwrap().title.clone(),
                    hit.snippet.as_ref().map(|(text, _)| text.clone()),
                )
            })
            .collect()
    }

    #[test]
    fn tool_output_is_searched_only_when_turned_on() {
        assert!(
            palette_hits_for("signature_roundtrip", false).is_empty(),
            "the index leaves tool output out"
        );

        let hits = palette_hits_for("signature_roundtrip", true);

        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].0, "Fix flaky webhook signature test");
        let snippet = hits[0].1.as_deref().unwrap();
        assert!(
            snippet.starts_with("Tool output · ") && snippet.contains("signature_roundtrip"),
            "{snippet}"
        );
    }

    #[test]
    fn a_live_append_is_followed_when_reading_the_latest_turn() {
        let mut rt = rune::App::new(spec(retry_session))
            .headless_runtime((1280.0, 820.0), rune::Env::new(true, 1.0));
        frames(&mut rt, 40);
        let scroll = format!(
            "transcript-scroll/{}",
            rt.state.open.as_ref().unwrap().key.row_key()
        );
        let before = block_keys(&rt.state).len();

        append_reply(&rt.state, "Follow-up two");
        wait_for_blocks(&mut rt, before);

        assert_eq!(
            rt.scroll_at_bottom(&scroll),
            Some(true),
            "the view follows the new turn"
        );
    }
}
