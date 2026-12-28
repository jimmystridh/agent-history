use rune::{row, text, Cursor, El, Phase, Tx};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit};
use rune_theme_opencode::icons;

use crate::catalog::SessionKey;
use crate::shortcuts::{with_hint, Command};
use crate::state::App;

const WIDTH: f32 = 188.;

impl App {
    pub fn keep_tab(&mut self) {
        if let Some(key) = self.selected.clone().filter(|k| !self.tabs.contains(k)) {
            self.tabs.push(key);
        }
    }

    pub fn open_tab(&mut self, key: SessionKey) {
        self.keep_tab();
        self.select(key);
        self.keep_tab();
    }

    pub fn tab_index(&self) -> Option<usize> {
        self.tabs
            .iter()
            .position(|k| Some(k) == self.selected.as_ref())
    }

    pub fn switch_tab(&mut self, index: usize, tx: &mut Tx) {
        if let Some(key) = self.tabs.get(index).cloned() {
            tx.blur();
            self.select(key.clone());
            tx.scroll_into_view(key.row_key());
        }
    }

    pub fn close_tab(&mut self, key: &SessionKey, tx: &mut Tx) {
        let Some(index) = self.tabs.iter().position(|k| k == key) else {
            return;
        };
        self.tabs.remove(index);
        if self.selected.as_ref() == Some(key) {
            self.switch_tab(index.min(self.tabs.len().saturating_sub(1)), tx);
        }
        if self.split.other.as_ref().is_some_and(|o| o.key == *key) {
            self.close_split();
        }
        if self.tabs.len() < 2 {
            self.tabs.clear();
        }
    }

    fn move_tab(&mut self, key: &SessionKey, target: usize) {
        let Some(from) = self.tabs.iter().position(|k| k == key) else {
            return;
        };
        let to = target.min(self.tabs.len() - 1);
        if from != to {
            let item = self.tabs.remove(from);
            self.tabs.insert(to, item);
        }
    }
}

pub fn view(s: &App, k: &'static Kit) -> Option<El> {
    if s.tabs.len() < 2 {
        return None;
    }
    let current = s.tab_index().unwrap_or_default();
    let capacity = ((s.tab_width - 100.) / WIDTH).floor().max(1.) as usize;
    let start = current
        .saturating_sub(capacity - 1)
        .min(s.tabs.len().saturating_sub(capacity));
    let mut bar = row()
        .key("session-tabs")
        .w_full()
        .h(39.)
        .px(8.)
        .center_y()
        .gap(4.)
        .on_layout(|s: &mut App, [_, _, w, _]| s.tab_width = w)
        .border_sides([0., 0., 1., 0.], k.c.border_weak);
    if s.tabs.len() > capacity {
        bar = bar.child(
            IconButton::new(&icons::CHEVRON_LEFT)
                .label("Previous tab")
                .variant(IconButtonVariant::GhostMuted)
                .on_press(|s: &mut App, tx: &mut Tx| {
                    crate::shortcuts::run(s, Command::PreviousTab, tx);
                })
                .build(k),
        );
    }
    for (index, key) in s.tabs.iter().enumerate().skip(start).take(capacity) {
        let Some(entry) = s.catalog.get(key) else {
            continue;
        };
        let selected = current == index;
        let close = key.clone();
        let drag = key.clone();
        let name = row()
            .key(format!("tab/{}", key.row_key()))
            .grow(1.)
            .min_w(0.)
            .h_full()
            .gap(7.)
            .center_y()
            .cursor(Cursor::Pointer)
            .role("button")
            .label(entry.title.clone())
            .on_drag(move |s: &mut App, d, tx: &mut Tx| {
                if matches!(d.phase, Phase::Down) {
                    d.data = index as f32;
                    s.switch_tab(index, tx);
                } else {
                    s.move_tab(
                        &drag,
                        (d.data + d.dx / (WIDTH + 4.)).round().max(0.) as usize,
                    );
                }
            })
            .child(super::harness_mark(key.harness, 14., k))
            .child(
                text(entry.title.clone())
                    .truncate()
                    .shrink()
                    .font(k.ty.small_medium)
                    .color(if selected {
                        k.c.text_base
                    } else {
                        k.c.text_muted
                    }),
            );
        bar = bar.child(
            row()
                .key(format!("strip/{}", key.row_key()))
                .h(29.)
                .w(WIDTH)
                .shrink()
                .center_y()
                .pl(9.)
                .pr(3.)
                .radius(k.radius.md)
                .fill(if selected {
                    k.c.surface_raised_hover
                } else {
                    rune::Color::TRANSPARENT
                })
                .hover_fill(k.c.surface_hover)
                .child(name)
                .child(
                    IconButton::new(&icons::CLOSE_SMALL)
                        .control_size(ControlSize::Small)
                        .variant(IconButtonVariant::GhostMuted)
                        .label("Close tab")
                        .help(with_hint("Close tab", Command::CloseTab))
                        .on_press(move |s: &mut App, tx: &mut Tx| s.close_tab(&close, tx))
                        .build(k)
                        .key(format!("tab-close/{}", key.row_key())),
                ),
        );
    }
    if s.tabs.len() > capacity {
        bar = bar.child(
            IconButton::new(&icons::CHEVRON_RIGHT)
                .label("Next tab")
                .variant(IconButtonVariant::GhostMuted)
                .on_press(|s: &mut App, tx: &mut Tx| {
                    crate::shortcuts::run(s, Command::NextTab, tx);
                })
                .build(k),
        );
    }
    Some(
        bar.child(
            IconButton::new(&icons::PLUS)
                .label("Open session tab")
                .help(with_hint("Open session tab", Command::Tab))
                .variant(IconButtonVariant::GhostMuted)
                .on_press(|s: &mut App| s.open_tab_picker())
                .build(k)
                .key("new-tab"),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{scenes, spec};
    use rune::{Key, KeyEvent, Mods, Runtime};
    fn runtime() -> Runtime<App> {
        let mut rt = rune::App::new(spec(|| {
            let mut s = crate::demo_app(false);
            scenes::open(&mut s, "Retry billing client");
            s.keep_tab();
            scenes::open(&mut s, "Fix flaky webhook");
            s
        }))
        .headless_runtime((1280., 820.), rune::Env::new(true, 1.));
        frames(&mut rt);
        rt
    }
    fn frames(rt: &mut Runtime<App>) {
        for _ in 0..15 {
            rt.frame(1. / 60.);
        }
    }
    fn command(c: char) -> KeyEvent {
        KeyEvent {
            key: Key::Command(c),
            mods: Mods {
                cmd: true,
                ..Default::default()
            },
        }
    }
    #[test]
    fn dragging_switching_and_closing_a_tab_follows_the_selected_session() {
        let mut rt = runtime();
        let first = rt.state.tabs[0].clone();
        let second = rt.state.tabs[1].clone();
        let [x, y, _, h] =
            rt.to_window(rt.presented(&format!("tab/{}", first.row_key())).unwrap().0);
        rt.pointer_down(x + 10., y + h / 2.);
        rt.pointer_move(x + WIDTH + 10., y + h / 2.);
        rt.pointer_up(x + WIDTH + 10., y + h / 2.);
        frames(&mut rt);
        assert_eq!(rt.state.tabs, [second.clone(), first.clone()]);
        assert_eq!(rt.state.selected.as_ref(), Some(&first));
        rt.key(command('1'));
        frames(&mut rt);
        assert_eq!(rt.state.selected.as_ref(), Some(&second));
        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods {
                ctrl: true,
                ..Default::default()
            },
        });
        frames(&mut rt);
        assert_eq!(rt.state.selected.as_ref(), Some(&first));
        let mut close = command('w');
        close.mods.shift = true;
        rt.key(close);
        frames(&mut rt);
        assert_eq!(rt.state.selected.as_ref(), Some(&second));
    }

    #[test]
    fn tab_picker_keeps_the_current_session_and_reuses_an_existing_tab() {
        let mut rt = runtime();
        let first = rt.state.tabs[0].clone();
        rt.key(command('t'));
        frames(&mut rt);
        let picker = rt.state.palette.as_ref().unwrap();
        assert!(picker.in_tab);
        let index = picker.hits.iter().position(|h| h.key == first).unwrap();
        rt.state.pick_palette(index);
        assert_eq!(rt.state.selected.as_ref(), Some(&first));
        assert_eq!(rt.state.tabs.len(), 2);
    }
}
