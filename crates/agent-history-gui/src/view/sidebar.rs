//! The sidebar: search, view controls, the Session list (By Project or By
//! Date) and the Archived / Settings entries.

use std::borrow::Cow;

use agent_history_lib::SessionOperation;
use agent_history_lib::{Activity, Harness, SessionScope};
use rune::Shadow;
use rune::{col, icon, row, text, Cursor, El, PopupMenu, Tx};
use rune_kit::shell::{RowStatus, Sidebar, SidebarHeader, SidebarRow};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit};
use rune_theme_opencode::icons;

use crate::catalog::{relative_time, Entry, RecentOrder, SessionKey, SidebarItem, SidebarMode};
use crate::state::App;
use crate::view::{glyphs, harness_mark, labels};

const ROW_HEIGHT: f32 = 46.0;

pub fn view(s: &App, k: &'static Kit) -> El {
    let items = s.items();
    let archive = s.scope == SessionScope::Archive;
    let search = SidebarRow::new("Search sessions")
        .icon(&icons::MAGNIFYING_GLASS)
        .detail("⌘K")
        .height(32.0)
        .on_select(|s: &mut App, _| s.open_palette())
        .build(k)
        .key("sidebar-search");
    let mode = mode_toggle(s.mode, k);
    let filter_label = s.filter.map(Harness::label).unwrap_or("All");
    let filter = menu_button(filter_label, "Filter by harness", k)
        .key("harness-filter")
        .on_press(open_filter_menu);
    let controls = row().w_full().gap(6.0).center_y().child(mode).child(filter);
    let label_filter = labels::filter_bar(s, k);
    let labels_section = labels::section(s, k);
    let order = (s.mode == SidebarMode::ByDate).then(|| {
        row()
            .key("recent-order-row")
            .w_full()
            .pl(8.0)
            .gap(2.0)
            .center_y()
            .child(text("Sort by").font(k.ty.small).color(k.c.text_faint))
            .child(
                menu_button(s.recent_order.label(), "Sort recent sessions by", k)
                    .key("recent-order")
                    .on_press(open_order_menu),
            )
    });
    let scope_row = if archive {
        SidebarRow::new("Back to sessions").icon(&icons::CHEVRON_LEFT)
    } else {
        SidebarRow::new("Archived").icon(&icons::ARCHIVE)
    };
    let scope_row = scope_row
        .height(32.0)
        .on_select(move |s: &mut App, _| {
            s.set_scope(if archive {
                SessionScope::Live
            } else {
                SessionScope::Archive
            })
        })
        .build(k)
        .key("sidebar-scope");
    let settings = SidebarRow::new("Settings")
        .icon(&icons::SETTINGS_GEAR)
        .detail("⌘,")
        .height(32.0)
        .on_select(|s: &mut App, _| s.open_settings())
        .build(k)
        .key("sidebar-settings");

    let mut sidebar = Sidebar::new()
        .label(if archive {
            "Archived sessions"
        } else {
            "Sessions"
        })
        .inset(0.0)
        .header_gap(6.0)
        .header_padding(0.0, 10.0)
        .row_gap(2.0)
        .header(super::projects::search_row(s, search, k))
        .header(controls);
    if let Some(project) = s.project_filter.as_deref() {
        sidebar = sidebar.header(super::projects::project_bar(project, items, k));
    }
    if let Some(order) = order {
        sidebar = sidebar.header(order);
    }
    if let Some(label_filter) = label_filter {
        sidebar = sidebar.header(label_filter);
    }
    if let Some(labels_section) = labels_section {
        sidebar = sidebar.footer(labels_section);
    }
    sidebar = sidebar.footer(scope_row).footer(settings);
    if archive {
        sidebar = sidebar.header(
            text("Archived sessions")
                .font(k.ty.small_medium)
                .color(k.c.text_faint)
                .pt(4.0)
                .key("archive-title"),
        );
    }
    let body = if items.is_empty() {
        let message = if !s.catalog.is_loaded() {
            "Loading…"
        } else if s.label_filter.is_active() {
            "No sessions with these labels"
        } else if archive {
            "No archived sessions"
        } else {
            "No sessions"
        };
        sidebar
            .body(
                col()
                    .pt(24.0)
                    .items_center()
                    .child(text(message).font(k.ty.ui).color(k.c.text_faint)),
            )
            .build(k)
    } else {
        let count = items.len();
        sidebar
            .row_height(ROW_HEIGHT)
            .virtual_rows(
                count,
                |s: &App, i| Cow::Owned(s.items().get(i).map(SidebarItem::key).unwrap_or_default()),
                move |s: &App, i| item_row(s, i, k),
            )
            .build(k)
    };
    body.on_hover_change(|s: &mut App, inside, tx: &mut Tx| s.hover_sidebar(inside, tx.t()))
}

fn item_row(s: &App, i: usize, k: &'static Kit) -> El {
    match s.items().get(i) {
        Some(SidebarItem::Group {
            key,
            title,
            count,
            collapsed,
        }) => {
            let group = key.clone();
            SidebarHeader::new(title.clone())
                .count(*count)
                .collapsed(*collapsed)
                .on_toggle(move |s: &mut App, _| s.toggle_group(&group))
                .build(k)
        }
        Some(SidebarItem::Session(key)) => {
            let Some(entry) = s.catalog.get(key) else {
                return rune::el();
            };
            let activity = (s.scope == SessionScope::Live)
                .then(|| s.activity.get(key).copied())
                .flatten();
            let subtitle = match s.mode {
                SidebarMode::ByProject => entry
                    .meta
                    .git_branch
                    .clone()
                    .unwrap_or_else(|| entry.source_label().to_string()),
                SidebarMode::ByDate => entry.project.name(),
            };
            let subtitle = match activity {
                Some(Activity::Waiting) => format!("Waiting for input · {subtitle}"),
                Some(Activity::Working) => format!("Working · {subtitle}"),
                Some(Activity::Idle) => format!("Idle · {subtitle}"),
                Some(Activity::Open) => format!("Open · {subtitle}"),
                None => subtitle,
            };
            let select_key = key.clone();
            let menu_key = key.clone();
            let mut row = SidebarRow::new(entry.title.clone())
                .height(ROW_HEIGHT)
                .avatar(harness_mark(entry.meta.harness, 16.0, k))
                .subtitle(subtitle)
                .trailing(row_actions(s, key, entry, k))
                .selected(s.selected.as_ref() == Some(key))
                .on_select(move |s: &mut App, tx| {
                    s.touch_sidebar(tx.t());
                    s.select(select_key.clone());
                });
            let recent_only = matches!(entry.meta.harness, Harness::Droid | Harness::Opencode)
                || s.demo.is_some();
            row = match activity {
                Some(Activity::Working) => row.status(RowStatus::Busy),
                Some(Activity::Waiting) => row.status(RowStatus::Attention),
                Some(Activity::Idle | Activity::Open) => row.status(RowStatus::Other(
                    icon(&icons::LOCK, 12.).color(k.c.text_muted),
                )),
                None if s.scope == SessionScope::Live
                    && recent_only
                    && entry.is_live(s.now_ms()) =>
                {
                    row.status(RowStatus::Busy)
                }
                None => row,
            };
            let hover_key = key.clone();
            row.build(k)
                .on_secondary_press(move |s: &mut App, press, tx: &mut Tx| {
                    crate::actions::open_session_menu(s, &menu_key, press.into(), tx);
                })
                .on_hover_change(move |s: &mut App, inside, _: &mut Tx| {
                    s.hover_row(&hover_key, inside)
                })
        }
        None => rune::el(),
    }
}

/// The row's time (after its Labels' dots, and a filled star when Starred),
/// which gives way under the pointer to a star toggle and an archive (or
/// restore) button in the same width, so the row never reflows.
fn row_actions(s: &App, key: &SessionKey, entry: &Entry, k: &'static Kit) -> El {
    const WIDTH: f32 = 48.0;
    let starred = s.is_starred(key);
    let session_labels = s.session_labels(key);
    let dots = labels::row_dots(&session_labels, k);
    let width = WIDTH + session_labels.len().min(labels::ROW_DOTS) as f32 * 10.0;
    let time = relative_time(entry.time_ms(s.catalog.order_by()), s.now_ms());
    let at_rest = row()
        .key("at-rest")
        .w(width)
        .h_full()
        .gap(4.0)
        .center_y()
        .justify_end()
        .children(dots)
        .children(starred.then(|| {
            icon(&glyphs::STAR_FILLED, 11.0)
                .color(k.c.warning.icon)
                .a11y_hidden()
        }))
        .child(
            text(time)
                .font(k.ty.small)
                .color(k.c.text_faint)
                .a11y_hidden(),
        )
        .group_opacity(1.0, 0.0);

    let star_key = key.clone();
    let star = IconButton::from_el_with(move |ink| {
        if starred {
            icon(&glyphs::STAR_FILLED, 14.0).color(k.c.warning.icon)
        } else {
            icon(&glyphs::STAR, 14.0).color(ink)
        }
    })
    .control_size(ControlSize::Small)
    .variant(IconButtonVariant::GhostMuted)
    .label(if starred { "Remove star" } else { "Star" })
    .help(crate::shortcuts::with_hint(
        if starred { "Remove star" } else { "Star" },
        crate::shortcuts::Command::Star,
    ))
    .on_press(move |s: &mut App| s.toggle_star(&star_key))
    .build(k)
    .key("star")
    .focusable(false);

    let mut hovered = row()
        .key("on-hover")
        .w(width)
        .h_full()
        .gap(2.0)
        .center_y()
        .justify_end()
        .absolute(0.0, 0.0)
        .group_opacity(0.0, 1.0)
        .child(star);
    if let Some(box_button) = archive_button(s, key, k) {
        hovered = hovered.child(box_button);
    }
    row()
        .key("row-actions")
        .w(width)
        .h_full()
        .child(at_rest)
        .child(hovered)
}

fn archive_button(s: &App, key: &SessionKey, k: &'static Kit) -> Option<El> {
    let (operation, glyph, label) = if s.scope == SessionScope::Archive {
        (
            SessionOperation::Unarchive,
            &glyphs::RESTORE,
            "Restore from archive",
        )
    } else {
        (SessionOperation::Archive, &icons::ARCHIVE, "Archive")
    };
    if !s.supports(key, operation) {
        return None;
    }
    let button = IconButton::new(glyph)
        .control_size(ControlSize::Small)
        .variant(IconButtonVariant::GhostMuted)
        .label(label);
    let blocker = s.blocker(key);
    let help = match (blocker, operation) {
        (Some(blocker), _) => blocker.reason(&label.to_lowercase()),
        (None, _) => crate::shortcuts::with_hint(label, crate::shortcuts::Command::Archive),
    };
    let action_key = key.clone();
    let built = k.disabled_dim_alpha(
        button
            .help(help)
            .on_press(move |s: &mut App, tx: &mut Tx| {
                crate::actions::press_archive_button(s, &action_key, operation, tx)
            })
            .build(k),
        blocker.is_some(),
        0.45,
    );
    Some(built.key("archive").focusable(false))
}

fn open_filter_menu(s: &mut App, tx: &mut Tx) {
    let selected = s.filter.map(Harness::badge).unwrap_or("all").to_string();
    let options = std::iter::once(("all".to_string(), "All harnesses".to_string())).chain(
        Harness::all()
            .iter()
            .map(|h| (h.badge().to_string(), h.label().to_string())),
    );
    let menu = PopupMenu::picker(options, &selected);
    tx.popup_menu(menu, "harness-filter", |s: &mut App, picked, _| {
        if let Some(picked) = picked {
            let filter = Harness::all().iter().copied().find(|h| h.badge() == picked);
            s.set_filter(filter);
        }
    });
}

fn open_order_menu(s: &mut App, tx: &mut Tx) {
    let options = RecentOrder::ALL
        .iter()
        .map(|order| (order.setting().to_string(), order.label().to_string()));
    let menu = PopupMenu::picker(options, s.recent_order.setting());
    tx.popup_menu(menu, "recent-order", |s: &mut App, picked, _| {
        if let Some(picked) = picked {
            s.set_recent_order(RecentOrder::from_setting(picked));
        }
    });
}

/// A compact label-and-chevron button that opens a picker menu.
fn menu_button(label: &str, accessible: &'static str, k: &Kit) -> El {
    row()
        .h(28.0)
        .px(8.0)
        .gap(4.0)
        .center_y()
        .radius(k.radius.md)
        .hover_fill(k.c.surface_hover)
        .cursor(Cursor::Pointer)
        .role("button")
        .label(accessible)
        .child(
            text(label.to_string())
                .font(k.ty.small_medium)
                .color(k.c.text_muted),
        )
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(k.c.icon_faint))
}

/// Projects / Recent: equal segments with the chosen one raised inside an
/// inset groove, sized by the sidebar rather than a fixed width.
fn mode_toggle(current: SidebarMode, k: &Kit) -> El {
    const HEIGHT: f32 = 30.0;
    const INSET: f32 = 3.0;
    // The theme's raised surfaces are darker than its groove in dark mode, so
    // the chosen segment would read as pressed in; pick tones that lift it.
    let (groove, raised) = if k.dark {
        (k.c.surface_base, k.c.surface_weak)
    } else {
        (k.c.surface_weak, k.c.surface_raised)
    };
    let segment = |label: &'static str, mode: SidebarMode| {
        let on = current == mode;
        let segment = row()
            .key(mode.setting())
            .grow(1.0)
            .min_w(0.0)
            .h(HEIGHT - 2.0 * INSET)
            .center()
            .radius(k.radius.md - INSET / 2.0)
            .cursor(Cursor::Pointer)
            .role("radio")
            .checked(on)
            .label(label)
            .on_press(move |s: &mut App| s.set_mode(mode))
            .child(text(label).font(k.ty.small_medium).truncate().color(if on {
                k.c.text_strong
            } else {
                k.c.text_muted
            }));
        if on {
            segment.fill(raised).box_shadow(Shadow {
                spread: 0.5,
                color: k.c.border_base,
                ..Default::default()
            })
        } else {
            segment.hover_fill(k.c.surface_hover)
        }
    };
    row()
        .key("sidebar-mode")
        .role("radiogroup")
        .label("Group sessions")
        .grow(1.0)
        .min_w(0.0)
        .h(HEIGHT)
        .padding(INSET)
        .gap(2.0)
        .radius(k.radius.md + INSET / 2.0)
        .fill(groove)
        .box_shadow(Shadow {
            spread: 0.5,
            color: k.c.border_weak,
            ..Default::default()
        })
        .child(segment("Projects", SidebarMode::ByProject))
        .child(segment("Recent", SidebarMode::ByDate))
}
