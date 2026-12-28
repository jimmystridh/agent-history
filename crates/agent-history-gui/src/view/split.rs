use rune::{col, row, text, Cursor, El, Phase};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit};
use rune_theme_opencode::icons;

use super::{glyphs, harness_mark, transcript};
use crate::{
    shortcuts::{with_hint, Command},
    state::App,
};

pub fn toggle(s: &App, k: &'static Kit) -> El {
    let stacked = s.split.other.is_some() && s.split.stacked;
    let label = if s.split.other.is_some() {
        "Keep focused session"
    } else {
        "Split view"
    };
    IconButton::new(if stacked {
        &glyphs::STACK
    } else {
        &glyphs::SPLIT
    })
    .variant(IconButtonVariant::GhostMuted)
    .label(label)
    .help(with_hint(
        label,
        if stacked {
            Command::Stack
        } else {
            Command::Split
        },
    ))
    .on_press(move |s: &mut App| s.toggle_split(stacked))
    .build(k)
    .key("split")
}

fn pane(s: &App, k: &'static Kit, second: bool) -> El {
    let Some(open) = s.pane(second) else {
        return col();
    };
    let selected = second == s.split.second;
    let key = &open.key;
    let title = s
        .catalog
        .get(key)
        .map(|e| e.title.clone())
        .unwrap_or_default();
    let focus = row()
        .grow(1.)
        .min_w(0.)
        .center_y()
        .gap(7.)
        .h(32.)
        .px(8.)
        .role("button")
        .label(format!("Focus {title}"))
        .cursor(Cursor::Pointer)
        .hover_fill(k.c.surface_hover)
        .on_press(move |s: &mut App| {
            if s.split.second != second {
                s.focus_other()
            }
        })
        .child(harness_mark(key.harness, 13., k))
        .child(
            text(title)
                .font(k.ty.ui_medium)
                .truncate()
                .shrink()
                .color(if selected {
                    k.c.text_base
                } else {
                    k.c.text_muted
                }),
        );
    let stacked = s.split.stacked;
    let layout = selected.then(|| {
        IconButton::new(if stacked {
            &glyphs::SPLIT
        } else {
            &glyphs::STACK
        })
        .control_size(ControlSize::Small)
        .variant(IconButtonVariant::GhostMuted)
        .label("Change split direction")
        .help(if stacked {
            "Show side by side"
        } else {
            "Stack vertically"
        })
        .on_press(move |s: &mut App| s.toggle_split(!stacked))
        .build(k)
    });
    let close = IconButton::new(&icons::CLOSE_SMALL)
        .control_size(ControlSize::Small)
        .variant(IconButtonVariant::GhostMuted)
        .label("Close pane")
        .help("Close pane")
        .on_press(move |s: &mut App| {
            if s.split.second == second {
                s.focus_other()
            }
            s.close_split()
        })
        .build(k);
    let border = if selected {
        k.c.border_focus
    } else {
        k.c.border_weak
    };
    col()
        .key(format!("pane/{}", key.row_key()))
        .min_w(0.)
        .min_h(0.)
        .clip_x()
        .clip_y()
        .child(
            row()
                .w_full()
                .center_y()
                .px(5.)
                .gap(4.)
                .child(focus)
                .children(layout)
                .child(close),
        )
        .child(row().w_full().h(2.).fill(border))
        .child(transcript::view(s, k, second).on_press(move |s: &mut App| {
            if second != s.split.second {
                s.focus_other();
            }
        }))
}

pub fn view(s: &App, k: &'static Kit) -> El {
    if s.split.other.is_none() {
        return transcript::view(s, k, false);
    }
    let stacked = s.split.stacked;
    let fraction = 0.5 + s.split.offset;
    let first = pane(s, k, false);
    let divider = rune::el()
        .key("split-divider")
        .hit()
        .fill(k.c.border_weak)
        .hover_fill(k.c.border_focus)
        .on_drag(move |s: &mut App, d, _| {
            if matches!(d.phase, Phase::Down) {
                d.data = s.split.offset;
            }
            let delta = if stacked { d.dy } else { d.dx };
            s.split.offset = (d.data + delta / s.split.extent.max(1.)).clamp(-0.2, 0.2);
        });
    let split = if stacked {
        col()
            .child(first.w_full().h_frac(fraction))
            .child(divider.w_full().h(4.).cursor(Cursor::ResizeRow))
    } else {
        row()
            .child(first.h_full().w_frac(fraction))
            .child(divider.h_full().w(4.).cursor(Cursor::ResizeColumn))
    };
    split
        .w_full()
        .min_h(0.)
        .grow(1.)
        .key("split-view")
        .on_layout(move |s: &mut App, [_, _, w, h]| s.split.extent = if stacked { h } else { w })
        .child(pane(s, k, true).grow(1.))
}
