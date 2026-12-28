//! The search palette, dialogs, find bar and toasts.

use rune::{col, row, text, Cursor, El, Key, KeyEvent, Tx};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, Dialog as KitDialog, Kit, Progress,
    SegmentedControl, Switch, TextInput, Toast,
};
use rune_theme_opencode::icons;

use crate::catalog::relative_time;
use crate::labeling::PaletteQuery;
use crate::semantic::{megabytes, SemanticView};
use crate::state::{App, Dialog, IndexStatus, Theme};
use crate::view::{harness_mark, labels};
use agent_history_lib::Terminal;

const PALETTE_ROWS: usize = 40;

pub fn palette(s: &App, k: &'static Kit, layer: &mut Vec<El>) {
    let Some(palette) = &s.palette else { return };
    let similar_title = palette
        .similar_to
        .as_ref()
        .and_then(|key| s.catalog.get(key))
        .map(|entry| entry.title.clone());
    let placeholder = match &similar_title {
        Some(_) => "Type to search instead".to_string(),
        None if palette.in_tab => "Open a session in a new tab".to_string(),
        None if s.semantic.is_on() => {
            "Search by words or meaning; \"quotes\" for exact words; label: narrows".to_string()
        }
        None => "Search titles, projects and transcripts; label: narrows".to_string(),
    };
    let input = TextInput::new(&palette.edit)
        .placeholder(placeholder)
        .leading_icon(&icons::MAGNIFYING_GLASS)
        .large()
        .plain()
        .on_edit_opt(|s: &mut App| s.palette.as_mut().map(|p| &mut p.edit))
        .on_change(|s: &mut App, _| s.update_palette())
        .on_key(palette_key)
        .on_submit(|s: &mut App, tx: &mut Tx| {
            if let Some(name) = s
                .palette
                .as_ref()
                .and_then(|p| p.suggestions.first().cloned())
            {
                s.complete_palette_label(&name);
                return;
            }
            let index = s.palette.as_ref().map_or(0, |p| p.selected);
            open_hit(s, index, tx);
        })
        .build(k)
        .key("palette-input");
    let suggestions: Vec<El> = palette
        .suggestions
        .iter()
        .filter_map(|name| {
            let label = s.labels.label(name)?;
            let name = name.clone();
            Some(
                row()
                    .key(format!("palette-label/{name}"))
                    .w_full()
                    .h(30.0)
                    .px(12.0)
                    .gap(10.0)
                    .center_y()
                    .radius(k.radius.md)
                    .hover_fill(k.c.surface_hover)
                    .cursor(Cursor::Pointer)
                    .role("option")
                    .label(format!("label:{name}"))
                    .on_press(move |s: &mut App| s.complete_palette_label(&name))
                    .child(labels::dot(label.color, 8.0, k))
                    .child(
                        text(format!("label:{}", label.name))
                            .font(k.ty.ui)
                            .color(k.c.text_base)
                            .grow(1.0),
                    )
                    .child(
                        text(s.label_count(&label.name).to_string())
                            .font(k.ty.small)
                            .color(k.c.text_faint),
                    ),
            )
        })
        .collect();
    let narrowing: Vec<El> = PaletteQuery::parse(&palette.edit.text)
        .labels
        .iter()
        .filter_map(|name| s.labels.label(name))
        .map(|label| labels::chip(label, None, k))
        .collect();
    let rows: Vec<El> = palette
        .hits
        .iter()
        .take(PALETTE_ROWS)
        .enumerate()
        .filter_map(|(i, hit)| {
            let entry = s.catalog.get(&hit.key)?;
            let selected = i == palette.selected;
            let mut body = col()
                .gap(2.0)
                .shrink()
                .child(
                    text(entry.title.clone())
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base)
                        .truncate(),
                )
                .child(
                    text(format!(
                        "{} · {}",
                        entry.project.name(),
                        relative_time(entry.activity_ms, s.now_ms())
                    ))
                    .font(k.ty.small)
                    .color(k.c.text_faint)
                    .truncate(),
                );
            if let Some((snippet, matches)) = &hit.snippet {
                body = body.child(highlighted(snippet, matches, k));
            }
            let similar_tag = (hit.by_meaning && palette.similar_to.is_none()).then(|| {
                Badge::new("Similar")
                    .variant(BadgeVariant::Subtle)
                    .build(k)
                    .key(format!("palette-similar/{}", hit.key.row_key()))
                    .mt(2.0)
            });
            Some(
                row()
                    .key(format!("palette-hit/{}", hit.key.row_key()))
                    .w_full()
                    .px(12.0)
                    .py(8.0)
                    .gap(10.0)
                    .radius(k.radius.md)
                    .fill(if selected {
                        k.c.surface_raised_hover
                    } else {
                        rune::Color::TRANSPARENT
                    })
                    .hover_fill(k.c.surface_hover)
                    .cursor(Cursor::Pointer)
                    .role("option")
                    .on_press(move |s: &mut App, tx: &mut Tx| open_hit(s, i, tx))
                    .child(harness_mark(entry.meta.harness, 16.0, k).mt(2.0))
                    .child(body.grow(1.0))
                    .children(similar_tag),
            )
        })
        .collect();
    let query_len = palette.edit.text.trim().chars().count();
    let status = match &s.index {
        _ if query_len == 0 && similar_title.is_some() => format!(
            "{} sessions similar in meaning to “{}”",
            palette.hits.len(),
            similar_title.as_deref().unwrap_or_default()
        ),
        _ if query_len > 0 && query_len < 3 && !s.semantic.is_on() => {
            "Type three characters to search transcripts".to_string()
        }
        IndexStatus::Starting => "Preparing transcript search…".to_string(),
        IndexStatus::Building(progress) => format!(
            "Indexing transcripts: {} of {}",
            progress.done, progress.total
        ),
        IndexStatus::Ready => format!("{} results", palette.hits.len()),
        IndexStatus::Failed(error) => format!("Transcript search unavailable: {error}"),
    };
    let status = match &s.semantic {
        SemanticView::Embedding { done, total } if *total > 0 && query_len > 0 => {
            format!("{status} · meaning search covers {done} of {total} new sessions so far")
        }
        _ => status,
    };
    let status = match palette.scanned {
        Some((scanned, total)) if scanned < total => {
            format!("{status} · reading tool output {scanned} of {total}")
        }
        Some((_, total)) => format!("{status} · read tool output of {total} sessions"),
        None => status,
    };
    let list = if rows.is_empty() {
        col().w_full().py(24.0).items_center().child(
            text(if similar_title.is_some() && query_len == 0 {
                "No similar sessions yet"
            } else {
                "No matching sessions"
            })
            .font(k.ty.ui)
            .color(k.c.text_faint),
        )
    } else {
        col()
            .key("palette-results")
            .w_full()
            .max_h(420.0)
            .scroll(Default::default())
            .px(6.0)
            .gap(2.0)
            .children(rows)
    };
    KitDialog::new("palette", "Search sessions")
        .header(false)
        .width(640.0)
        .fit()
        .body_padded(false)
        .open(true)
        .on_close(|s: &mut App| s.palette = None)
        .child(
            col()
                .w_full()
                .child(col().w_full().px(10.0).pt(10.0).pb(6.0).child(input))
                .children((!narrowing.is_empty()).then(|| {
                    row()
                        .key("palette-labels")
                        .w_full()
                        .px(16.0)
                        .pb(6.0)
                        .gap(6.0)
                        .center_y()
                        .child(text("Labelled").font(k.ty.small).color(k.c.text_faint))
                        .children(narrowing)
                }))
                .children((!suggestions.is_empty()).then(|| {
                    col()
                        .key("palette-suggestions")
                        .w_full()
                        .px(6.0)
                        .pb(6.0)
                        .gap(1.0)
                        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak)
                        .children(suggestions)
                })),
        )
        .child(list)
        .child(
            row()
                .w_full()
                .px(16.0)
                .py(8.0)
                .child(text(status).font(k.ty.small).color(k.c.text_faint)),
        )
        .build(k, layer);
}

fn palette_key(s: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    let Some(palette) = &mut s.palette else {
        return false;
    };
    let count = palette.hits.len().min(PALETTE_ROWS);
    if event.key == Key::Tab {
        if let Some(name) = palette.suggestions.first().cloned() {
            s.complete_palette_label(&name);
            return true;
        }
    }
    let Some(palette) = &mut s.palette else {
        return false;
    };
    match event.key {
        Key::Down if count > 0 => {
            palette.selected = (palette.selected + 1) % count;
            true
        }
        Key::Up if count > 0 => {
            palette.selected = (palette.selected + count - 1) % count;
            true
        }
        _ => false,
    }
}

fn open_hit(s: &mut App, index: usize, tx: &mut Tx) {
    if let Some(key) = s.pick_palette(index) {
        tx.scroll_into_view(key.row_key());
    }
}

fn highlighted(snippet: &str, matches: &[std::ops::Range<usize>], k: &Kit) -> El {
    let mut pieces = row().shrink().pt(2.0);
    let mut at = 0;
    let flat: String = snippet.replace('\n', " ");
    for range in matches.iter().filter(|r| {
        r.end <= flat.len() && flat.is_char_boundary(r.start) && flat.is_char_boundary(r.end)
    }) {
        if range.start < at {
            continue;
        }
        if range.start > at {
            pieces = pieces.child(
                text(flat[at..range.start].to_string())
                    .font(k.ty.small)
                    .color(k.c.text_muted),
            );
        }
        pieces = pieces.child(
            text(flat[range.clone()].to_string())
                .font(k.ty.small_medium)
                .color(k.c.text_base)
                .fill(k.c.surface_raised_hover)
                .radius(2.0),
        );
        at = range.end;
    }
    if at < flat.len() {
        pieces = pieces.child(
            text(flat[at..].to_string())
                .font(k.ty.small)
                .color(k.c.text_muted)
                .truncate(),
        );
    }
    pieces.clip_soft(0.0)
}

pub fn dialog(s: &App, k: &'static Kit, layer: &mut Vec<El>) {
    let Some(dialog) = &s.dialog else { return };
    match dialog {
        Dialog::Rename { edit, .. } => {
            text_dialog(k, layer, "rename", "Rename session", None, edit, "Rename")
        }
        Dialog::Repath { edit, .. } => text_dialog(
            k,
            layer,
            "repath",
            "Move session to directory",
            Some("Resume will start the agent in this directory."),
            edit,
            "Move",
        ),
        Dialog::Settings(form) => settings_dialog(s, form, k, layer),
        Dialog::Shortcuts => shortcuts_dialog(k, layer),
    }
}

fn key_cap(glyph: &str, k: &'static Kit) -> El {
    text(glyph.to_string())
        .font(k.ty.small_medium)
        .color(k.c.text_base)
        .fill(k.c.surface_hover)
        .border(1.0, k.c.border_base)
        .radius(4.0)
        .px(6.0)
        .py(1.0)
}

fn shortcut_row(description: &str, keys: Vec<El>, k: &'static Kit) -> El {
    let mut caps = row().gap(4.0).center_y();
    for (index, cap) in keys.into_iter().enumerate() {
        if index > 0 {
            caps = caps.child(text("or").font(k.ty.small).color(k.c.text_faint));
        }
        caps = caps.child(cap);
    }
    row()
        .w_full()
        .h(26.0)
        .center_y()
        .justify_between()
        .child(
            text(description.to_string())
                .font(k.ty.ui)
                .color(k.c.text_muted),
        )
        .child(caps)
}

fn shortcuts_dialog(k: &'static Kit, layer: &mut Vec<El>) {
    let heading = |title: &str| {
        text(title.to_string())
            .font(k.ty.small_medium)
            .color(k.c.text_faint)
            .pt(6.0)
    };
    let mut body = col()
        .w_full()
        .max_h(570.)
        .scroll(Default::default())
        .px(24.0)
        .pb(20.0)
        .gap(2.0);
    for (group, bindings) in crate::shortcuts::GROUPS {
        body = body.child(heading(group));
        for binding in *bindings {
            let caps = binding
                .keys
                .iter()
                .map(|keys| key_cap(&keys.glyph(), k))
                .collect();
            body = body.child(shortcut_row(binding.description, caps, k));
        }
    }
    for (keys, description) in crate::shortcuts::NAVIGATION {
        body = body.child(shortcut_row(description, vec![key_cap(keys, k)], k));
    }
    KitDialog::new("shortcuts", "Keyboard shortcuts")
        .width(460.0)
        .fit()
        .open(true)
        .description("Letter keys work when you're not typing in a field.")
        .on_close(|s: &mut App| s.dialog = None)
        .child(body)
        .build(k, layer);
}

fn text_dialog(
    k: &'static Kit,
    layer: &mut Vec<El>,
    key: &str,
    title: &str,
    description: Option<&str>,
    edit: &rune::TextEdit,
    action: &str,
) {
    let input = TextInput::new(edit)
        .on_edit_opt(|s: &mut App| match &mut s.dialog {
            Some(Dialog::Rename { edit, .. } | Dialog::Repath { edit, .. }) => Some(edit),
            _ => None,
        })
        .on_submit(|s: &mut App, _| crate::actions::submit_dialog(s))
        .build(k)
        .key(format!("{key}-input"));
    let buttons = row()
        .w_full()
        .gap(8.0)
        .justify_end()
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut App| s.dialog = None)
                .build(k)
                .key("dialog-cancel"),
        )
        .child(
            Button::new(action)
                .on_press(crate::actions::submit_dialog)
                .build(k)
                .key("dialog-submit"),
        );
    let mut dialog = KitDialog::new(key, title)
        .width(440.0)
        .fit()
        .open(true)
        .on_close(|s: &mut App| s.dialog = None);
    if let Some(description) = description {
        dialog = dialog.description(description);
    }
    dialog
        .child(
            col()
                .w_full()
                .px(24.0)
                .pb(20.0)
                .gap(16.0)
                .child(input)
                .child(buttons),
        )
        .build(k, layer);
}

fn settings_dialog(
    s: &App,
    form: &crate::state::SettingsForm,
    k: &'static Kit,
    layer: &mut Vec<El>,
) {
    let section = |title: &str| {
        text(title.to_string())
            .font(k.ty.ui_medium)
            .color(k.c.text_base)
            .pt(8.0)
    };
    let commands = form.commands.iter().map(|(harness, edit)| {
        let harness = *harness;
        let input = TextInput::new(edit)
            .on_edit_opt(move |s: &mut App| match &mut s.dialog {
                Some(Dialog::Settings(form)) => form
                    .commands
                    .iter_mut()
                    .find(|(h, _)| *h == harness)
                    .map(|(_, e)| e),
                _ => None,
            })
            .on_change(move |s: &mut App, _| s.save_harness_command(harness))
            .build(k)
            .key(format!("command/{}", harness.badge()))
            .grow(1.0);
        row()
            .w_full()
            .gap(12.0)
            .center_y()
            .child(
                text(harness.label())
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .w(100.0),
            )
            .child(input)
    });
    let installed: Vec<Terminal> = Terminal::ALL
        .into_iter()
        .filter(|t| t.is_installed())
        .collect();
    let labels: Vec<&str> = installed.iter().map(|t| t.label()).collect();
    let current = s.terminal();
    let terminals = SegmentedControl::new(&labels, installed.iter().position(|t| *t == current))
        .label("Terminal")
        .on_pick(move |s: &mut App, i, _| {
            if let Some(terminal) = Terminal::ALL
                .into_iter()
                .filter(|t| t.is_installed())
                .nth(i)
            {
                s.set_terminal(terminal);
            }
        })
        .build(k)
        .key("settings-terminal");
    let theme_labels: Vec<&str> = Theme::ALL.iter().map(|t| t.label()).collect();
    let themes =
        SegmentedControl::new(&theme_labels, Theme::ALL.iter().position(|t| *t == s.theme))
            .label("Appearance")
            .on_pick(|s: &mut App, i, _| s.set_theme(Theme::ALL[i]))
            .build(k)
            .key("settings-theme");
    let index = match &s.index {
        IndexStatus::Starting => "Starting…".to_string(),
        IndexStatus::Building(progress) => {
            format!("Indexing {} of {} sessions", progress.done, progress.total)
        }
        IndexStatus::Ready => "Up to date".to_string(),
        IndexStatus::Failed(error) => format!("Unavailable: {error}"),
    };
    let body = col()
        .w_full()
        .px(24.0)
        .pb(24.0)
        .gap(10.0)
        .child(section("Appearance"))
        .child(themes)
        .child(section("Keyboard"))
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .justify_between()
                .child(
                    text("Press ? to see every shortcut.")
                        .font(k.ty.small)
                        .color(k.c.text_muted),
                )
                .child(
                    Button::new("Show shortcuts")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut App| {
                            s.commit_label_names();
                            s.dialog = Some(Dialog::Shortcuts);
                        })
                        .build(k)
                        .key("settings-shortcuts"),
                ),
        )
        .child(section("Resume in"))
        .child(terminals)
        .child(section("Harness commands"))
        .child(
            text("Used to resume sessions. May include arguments, e.g. `claude --model sonnet`.")
                .font(k.ty.small)
                .color(k.c.text_faint)
                .wrap(),
        )
        .children(commands)
        .child(section("Labels"))
        .child(labels::settings_list(s, form, k))
        .child(section("Semantic search"))
        .child(semantic_settings(s, k))
        .child(section("Transcript search"))
        .child(
            row()
                .w_full()
                .gap(16.0)
                .center_y()
                .justify_between()
                .child(
                    col()
                        .gap(2.0)
                        .child(
                            text("Also search tool output")
                                .font(k.ty.ui)
                                .color(k.c.text_base),
                        )
                        .child(
                            text("Reads every session after each search, so it is slower")
                                .font(k.ty.small)
                                .color(k.c.text_faint),
                        ),
                )
                .child(
                    Switch::new(s.search_tool_output)
                        .label("Also search tool output")
                        .hide_label()
                        .on_toggle(|s: &mut App| s.toggle_tool_output_search())
                        .build(k)
                        .key("settings-search-tool-output"),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .justify_between()
                .child(text(index).font(k.ty.small).color(k.c.text_muted))
                .child(
                    Button::new("Rebuild index")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut App| s.rebuild_index())
                        .build(k)
                        .key("settings-rebuild-index"),
                ),
        );
    KitDialog::new("settings", "Settings")
        .width(520.0)
        .fit()
        .open(true)
        .on_close(|s: &mut App| {
            s.commit_label_names();
            s.dialog = None;
        })
        .child(body)
        .build(k, layer);
}

/// Settings › Semantic search: what it is, its state, and the buttons that
/// turn it on, rebuild it, or delete it.
fn semantic_settings(s: &App, k: &'static Kit) -> El {
    let about = text(format!(
        "Also finds sessions by meaning, in Swedish and English. Downloads a {} model once; \
         everything runs on this Mac and nothing is sent anywhere.",
        megabytes(agent_history_lib::SemanticSearch::download_bytes())
    ))
    .font(k.ty.small)
    .color(k.c.text_faint)
    .wrap();
    let state = match (&s.semantic, s.semantic_confirm_remove) {
        (SemanticView::Ready { .. } | SemanticView::Embedding { .. }, true) => format!(
            "Remove deletes the model and index ({}). Click Remove again to confirm.",
            megabytes(s.semantic_search.disk_bytes())
        ),
        (SemanticView::Ready { sessions }, false) if s.demo.is_none() => format!(
            "On · {sessions} sessions embedded · {}",
            megabytes(s.semantic_search.disk_bytes())
        ),
        (view, _) => view.describe(),
    };
    let button = |label: &str, variant: ButtonVariant, key: &str, act: fn(&mut App)| {
        Button::new(label)
            .variant(variant)
            .on_press(move |s: &mut App| act(s))
            .build(k)
            .key(format!("settings-semantic-{key}"))
    };
    let buttons: Vec<El> = match &s.semantic {
        SemanticView::Unavailable => Vec::new(),
        SemanticView::Off => vec![button(
            "Turn on",
            ButtonVariant::Neutral,
            "on",
            App::turn_on_semantic,
        )],
        SemanticView::Failed(_) => vec![
            button(
                "Try again",
                ButtonVariant::Neutral,
                "on",
                App::turn_on_semantic,
            ),
            button(
                "Remove",
                ButtonVariant::Ghost,
                "remove",
                App::remove_semantic,
            ),
        ],
        SemanticView::Downloading { .. } => vec![button(
            "Cancel",
            ButtonVariant::Ghost,
            "remove",
            App::remove_semantic,
        )],
        SemanticView::Embedding { .. } | SemanticView::Ready { .. } => vec![
            button(
                "Rebuild",
                ButtonVariant::Ghost,
                "rebuild",
                App::rebuild_semantic,
            ),
            button(
                "Remove",
                if s.semantic_confirm_remove {
                    ButtonVariant::Danger
                } else {
                    ButtonVariant::Ghost
                },
                "remove",
                App::remove_semantic,
            ),
        ],
    };
    col()
        .key("settings-semantic")
        .w_full()
        .gap(8.0)
        .child(about)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .justify_between()
                .child(
                    text(state)
                        .key("settings-semantic-state")
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .wrap()
                        .shrink(),
                )
                .child(row().gap(6.0).children(buttons)),
        )
        .children(s.semantic.progress().map(|fraction| {
            Progress::new(Some(fraction))
                .build(k)
                .key("settings-semantic-progress")
        }))
}

pub fn find_bar(s: &App, k: &'static Kit) -> El {
    let Some(find) = &s.find else {
        return rune::el();
    };
    let count = if find.edit.text.trim().is_empty() {
        String::new()
    } else if find.matches.is_empty() {
        "No matches".to_string()
    } else {
        format!("{} of {}", find.current + 1, find.matches.len())
    };
    let input = TextInput::new(&find.edit)
        .placeholder("Find in transcript")
        .leading_icon(&icons::MAGNIFYING_GLASS)
        .width(Some(280.0))
        .on_edit_opt(|s: &mut App| s.find.as_mut().map(|f| &mut f.edit))
        .on_change(|s: &mut App, tx: &mut Tx| {
            s.refresh_find();
            if let Some(key) = s.current_find_match().and_then(|key| s.find_target(key)) {
                tx.scroll_into_view(key);
            }
        })
        .on_key(|s: &mut App, event: &KeyEvent, _: &mut Tx| {
            if event.key == Key::Escape {
                s.find = None;
                return true;
            }
            false
        })
        .on_submit(|s: &mut App, tx: &mut Tx| {
            if let Some(key) = s.step_find(true).and_then(|key| s.find_target(&key)) {
                tx.scroll_into_view(key);
            }
        })
        .build(k)
        .key("find-input");
    row()
        .key("find-bar")
        .w_full()
        .px(16.0)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .justify_end()
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak)
        .child(input)
        .child(text(count).font(k.ty.small).color(k.c.text_faint))
        .child(
            Button::new("Done")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut App| s.find = None)
                .build(k)
                .key("find-done"),
        )
}

pub fn toasts(s: &App, k: &'static Kit, layer: &mut Vec<El>) {
    if s.toasts.is_empty() && !s.semantic_prompt {
        return;
    }
    let offer = s.semantic_prompt.then(|| {
        Toast::new("semantic-offer", "Find sessions by meaning")
            .description(format!(
            "Semantic search also finds sessions about what you're looking for, in Swedish and \
             English. It downloads a {} model once and runs on this Mac; nothing is sent \
             anywhere. You can turn it on later in Settings.",
            megabytes(agent_history_lib::SemanticSearch::download_bytes())
        ))
            .icon(k, &icons::MAGNIFYING_GLASS)
            .action(k, "Turn on", true, |s: &mut App, _: &mut Tx| {
                s.turn_on_semantic()
            })
            .action(k, "Not now", false, |s: &mut App, _: &mut Tx| {
                s.dismiss_semantic_prompt()
            })
            .on_close(|s: &mut App| s.dismiss_semantic_prompt())
            .width(380.0)
            .build(k)
    });
    let toasts = s.toasts.iter().map(|toast| {
        let mut built = Toast::new(format!("toast/{}", toast.id), toast.title.clone());
        if let Some(detail) = &toast.detail {
            built = built.description(detail.clone());
        }
        if toast.undo.is_some() {
            let id = toast.id;
            built = built.action(k, "Undo", false, move |s: &mut App, _: &mut Tx| {
                crate::actions::undo(s, Some(id))
            });
        }
        let glyph = if toast.failed {
            &icons::WARNING
        } else {
            &icons::CIRCLE_CHECK
        };
        built.icon(k, glyph).width(360.0).build(k)
    });
    layer.push(
        col()
            .key("toasts")
            .pin(None, None, Some(20.0), Some(20.0))
            .gap(8.0)
            .items_end()
            .children(offer)
            .children(toasts),
    );
}
