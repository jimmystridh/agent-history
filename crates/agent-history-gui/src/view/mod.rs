//! The window: sidebar, the open Session (header, Transcript, footer) and
//! the overlays (search palette, dialogs, toasts).

mod glyphs;
pub mod labels;
mod overlays;
pub mod projects;
pub mod sidebar;
mod split;
mod tabs;
pub mod transcript;

use agent_history_lib::{Harness, TokenUsage};
use rune::{col, icon, row, text, Cx, El, Spring, Tx};
use rune_kit::shell::{PaneMotion, SidebarToggle, SplitView, Toolbar};
use rune_kit::{Badge, ControlSize, IconButton, IconButtonVariant, Kit};
use rune_theme_opencode::{icons, provider_icons};

use crate::state::App;

pub fn view(s: &App, cx: &mut Cx<App>) -> El {
    let k: &'static Kit = rune_theme_opencode::kit(s.theme.is_dark(cx.system_dark()));
    let mut layer = Vec::new();
    let main = col()
        .key("main")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(overlays::find_bar(s, k))
        .children(tabs::view(s, k))
        .child(split::view(s, k))
        .child(footer(s, k));
    let shell = SplitView::new(main)
        .sidebar(
            &s.sidebar,
            |s: &mut App| &mut s.sidebar,
            sidebar::view(s, k),
        )
        .toolbar(toolbar(s, k))
        .titlebar_inset(cx.titlebar_inset())
        .frame_inset(8.0)
        .toolbar_in_panel()
        .sidebar_padding(18.0, 10.0)
        .sidebar_toggle(
            SidebarToggle::new()
                .size(ControlSize::Large)
                .past_lights(16.0)
                .edge(18.0)
                .gap(4.0)
                .in_header(),
        )
        .pane_motion(PaneMotion::new().spring(Spring::new(0.3, 0.0)))
        .reduced_motion(cx.is_reduced_motion())
        .build(k);
    overlays::palette(s, k, &mut layer);
    projects::projects(s, k, &mut layer);
    overlays::dialog(s, k, &mut layer);
    labels::picker(s, k, &mut layer);
    overlays::toasts(s, k, &mut layer);
    rune_kit::root(shell, layer)
}

fn toolbar(s: &App, k: &'static Kit) -> Toolbar {
    let Some(entry) = s.selected_entry() else {
        return Toolbar::new().title("Agent History");
    };
    let project = entry.project_key().into_owned();
    let title = row()
        .key("breadcrumb")
        .gap(6.0)
        .center_y()
        .shrink()
        .child(
            text(entry.project.name())
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .key("filter-current-project")
                .truncate()
                .role("button")
                .label("Show only this project")
                .help("Show only this project")
                .cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut App| s.filter_project(Some(project.clone()))),
        )
        .child(text("/").font(k.ty.ui).color(k.c.text_faint))
        .child(
            text(entry.title.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .truncate(),
        );
    let key = entry.key();
    let title = if s.is_starred(&key) {
        let star_key = key.clone();
        title.child(
            IconButton::from_el_with(move |_| {
                icon(&glyphs::STAR_FILLED, 13.0).color(k.c.warning.icon)
            })
            .control_size(ControlSize::Small)
            .variant(IconButtonVariant::GhostMuted)
            .label("Remove star")
            .help(crate::shortcuts::with_hint(
                "Remove star",
                crate::shortcuts::Command::Star,
            ))
            .on_press(move |s: &mut App| s.toggle_star(&star_key))
            .build(k)
            .key("header-star"),
        )
    } else {
        title
    };
    let title = title.child(labels::header_labels(s, &key, k));
    let menu = IconButton::new(&icons::OUTLINE_DOTS)
        .variant(IconButtonVariant::GhostMuted)
        .label("Session actions")
        .help(crate::shortcuts::with_hint(
            "Session actions",
            crate::shortcuts::Command::SessionMenu,
        ))
        .on_press(move |s: &mut App, tx: &mut Tx| {
            crate::actions::open_session_menu(s, &key, "session-actions".into(), tx)
        })
        .build(k)
        .key("session-actions");
    let badge = row().gap(6.0).center_y().child(
        Badge::new(entry.source_label())
            .leading(harness_mark(entry.meta.harness, 12.0, k))
            .build(k),
    );
    Toolbar::new().leading(title).trailing(
        row()
            .gap(6.0)
            .center_y()
            .child(badge)
            .child(split::toggle(s, k))
            .child(menu),
    )
}

fn footer(s: &App, k: &'static Kit) -> El {
    let Some(open) = &s.open else {
        return rune::el();
    };
    let meta = &open.meta;
    let mut left = row().gap(6.0).center_y().shrink();
    if let Some(path) = &meta.path {
        left = left
            .child(icon(&icons::FOLDER, 12.0).color(k.c.icon_faint))
            .child(
                text(s.display_path(path))
                    .font(k.ty.small)
                    .color(k.c.text_faint)
                    .truncate_head(),
            );
    }
    if let Some(branch) = &meta.git_branch {
        left = left
            .child(icon(&icons::BRANCH, 12.0).color(k.c.icon_faint).ml(8.0))
            .child(
                text(branch.clone())
                    .font(k.ty.small)
                    .color(k.c.text_faint)
                    .truncate(),
            );
    }
    let model = open
        .transcript
        .as_ref()
        .and_then(|t| t.turns.iter().rev().find_map(|turn| turn.model.clone()))
        .or_else(|| meta.model.clone());
    let mut right = row().gap(10.0).center_y();
    if let Some(model) = model {
        right = right.child(text(model).font(k.ty.small).color(k.c.text_faint));
    }
    if let Some(usage) = open
        .transcript
        .as_ref()
        .and_then(|t| t.usage)
        .filter(|u| !u.is_empty())
    {
        right = right.child(
            text(usage_line(usage))
                .font(k.ty.small)
                .color(k.c.text_faint)
                .key("token-usage"),
        );
    }
    row()
        .key("footer")
        .w_full()
        .h(30.0)
        .px(16.0)
        .gap(12.0)
        .center_y()
        .justify_between()
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(left)
        .child(right)
}

pub fn usage_line(usage: TokenUsage) -> String {
    let mut parts = vec![
        format!("{} in", compact(usage.input)),
        format!("{} out", compact(usage.output)),
    ];
    if usage.cached > 0 {
        parts.push(format!("{} cached", compact(usage.cached)));
    }
    parts.join(" · ")
}

fn compact(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{:.1}k", n as f64 / 1_000.0),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

/// The Harness's mark: its provider logo, or its initial when it has none.
pub fn harness_mark(harness: Harness, size: f32, k: &Kit) -> El {
    let provider = match harness {
        Harness::Claude => Some("anthropic"),
        Harness::Codex => Some("openai"),
        Harness::Opencode => Some("opencode"),
        Harness::Antigravity => Some("google"),
        Harness::Droid => None,
    };
    match provider.and_then(provider_icons::named) {
        Some(mark) => icon(mark, size).color(k.c.icon_base),
        None => row()
            .size(size, size)
            .radius(size * 0.25)
            .center()
            .fill(k.c.icon_muted)
            .child(
                text("D")
                    .font(k.ty.text_xsmall_medium)
                    .color(k.c.text_inverse),
            ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_counts_read_compactly() {
        let usage = TokenUsage {
            input: 128_400,
            output: 12_100,
            cached: 0,
        };
        assert_eq!(usage_line(usage), "128.4k in · 12.1k out");
        assert_eq!(compact(2_500_000), "2.5M");
    }
}
