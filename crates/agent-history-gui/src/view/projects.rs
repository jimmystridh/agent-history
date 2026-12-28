use rune::{col, icon, row, text, Cursor, El, Tx};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit};
use rune_theme_opencode::icons;

use super::glyphs;
use crate::catalog::SidebarItem;
use crate::state::App;

fn project_title(path: &str) -> String {
    if path == "unknown" {
        return "No directory".to_string();
    }
    std::path::Path::new(path)
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or(path)
        .to_owned()
}

pub fn search_row(s: &App, search: El, k: &Kit) -> El {
    row()
        .center_y()
        .w_full()
        .gap(4.)
        .child(row().grow(1.).min_w(0.).child(search))
        .child(
            IconButton::new(&icons::FOLDER)
                .variant(IconButtonVariant::GhostMuted)
                .label("Filter by project")
                .help("Filter by project")
                .pressed(s.project_filter.is_some())
                .on_press(open_project_menu)
                .build(k)
                .key(PROJECT_FILTER),
        )
}

const PROJECT_FILTER: &str = "project-filter";

struct ProjectOption {
    name: String,
    path: String,
    count: usize,
    rank: u8,
    pinned: bool,
}

fn project_options(s: &App, query: &str) -> Vec<ProjectOption> {
    let mut counts = std::collections::HashMap::new();
    for entry in s.catalog.entries() {
        *counts.entry(entry.project_key()).or_insert(0usize) += 1;
    }
    let query = query.trim().to_lowercase();
    let mut projects: Vec<_> = counts
        .into_iter()
        .filter_map(|(key, count)| {
            let name = project_title(&key);
            let folder = name.to_lowercase();
            let searchable = format!("{name} {key}").replace('\\', "/").to_lowercase();
            if !query
                .split_whitespace()
                .all(|word| searchable.contains(&word.replace('\\', "/")))
            {
                return None;
            }
            let rank = if query.is_empty() || folder == query {
                0
            } else if folder.starts_with(&query) {
                1
            } else if folder.contains(&query) {
                2
            } else {
                3
            };
            Some(ProjectOption {
                rank,
                pinned: s.pinned_projects.contains(key.as_ref()),
                name,
                path: key.into_owned(),
                count,
            })
        })
        .collect();
    projects.sort_by_cached_key(|p| (p.rank, !p.pinned, p.name.to_lowercase(), p.path.clone()));
    projects
}

fn open_project_menu(s: &mut App, _: &mut Tx) {
    let mut edit = rune::TextEdit::new("");
    edit.focused = true;
    s.project_picker = Some(crate::state::ProjectPicker { edit, selected: 0 });
}

pub fn projects(s: &App, k: &'static Kit, layer: &mut Vec<El>) {
    use rune::{Key, KeyEvent};
    use rune_kit::{Dialog, TextInput};
    let Some(p) = &s.project_picker else { return };
    let options = project_options(s, &p.edit.text);
    let all = p.edit.text.trim().is_empty();
    let count = options.len() + usize::from(all);
    let selected = p.selected.min(count.saturating_sub(1));
    let input = TextInput::new(&p.edit)
        .label("Search projects")
        .placeholder("Search projects by name or path")
        .leading_icon(&icons::MAGNIFYING_GLASS)
        .large()
        .plain()
        .on_edit_opt(|s: &mut App| s.project_picker.as_mut().map(|p| &mut p.edit))
        .on_change(|s: &mut App, tx: &mut Tx| {
            if let Some(p) = &mut s.project_picker {
                p.selected = 0;
            }
            tx.scroll_to_instant("project-options", 0., 0.);
        })
        .on_key(move |s: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let Some(p) = &mut s.project_picker else {
                return false;
            };
            p.selected = match event.key {
                Key::Down if count > 0 => (selected + 1) % count,
                Key::Up if count > 0 => (selected + count - 1) % count,
                _ => return false,
            };
            tx.scroll_into_view(format!("project-choice/{}", p.selected));
            true
        })
        .on_submit(move |s: &mut App, _: &mut Tx| {
            let Some(p) = &s.project_picker else { return };
            if all && selected == 0 {
                s.filter_project(None);
            } else if let Some(item) = project_options(s, &p.edit.text)
                .into_iter()
                .nth(selected - usize::from(all))
            {
                s.filter_project(Some(item.path));
            }
        })
        .build(k)
        .key("project-input");
    let mut search = row()
        .w_full()
        .center_y()
        .px(10.)
        .py(8.)
        .child(col().grow(1.).min_w(0.).child(input));
    if !p.edit.text.is_empty() {
        search = search.child(
            IconButton::new(&icons::CLOSE_SMALL)
                .variant(IconButtonVariant::GhostMuted)
                .label("Clear project search")
                .help("Clear search")
                .on_press(|s: &mut App, tx: &mut Tx| {
                    open_project_menu(s, tx);
                    tx.scroll_to_instant("project-options", 0., 0.);
                })
                .build(k)
                .key("clear-project-search"),
        );
    }
    let mut list = col()
        .w_full()
        .key("project-options")
        .scroll(Default::default())
        .max_h(364.)
        .px(8.)
        .gap(2.);
    if count == 0 {
        list = list.child(
            text("No matching projects")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .padding(14.),
        );
    }
    for (i, option) in std::iter::once(None)
        .filter(|_| all)
        .chain(options.into_iter().map(Some))
        .enumerate()
    {
        let key = option.as_ref().map(|o| o.path.clone());
        let current = key == s.project_filter;
        let name = option.as_ref().map_or("All projects", |o| o.name.as_str());
        let mut item = row()
            .w_full()
            .center_y()
            .key(format!("project-choice/{i}"))
            .px(6.)
            .radius(k.radius.md)
            .hover_fill(k.c.surface_hover)
            .fill(if selected == i {
                k.c.surface_raised_hover
            } else {
                rune::Color::TRANSPARENT
            });
        let mut choose = row()
            .grow(1.)
            .min_w(0.)
            .center_y()
            .px(7.)
            .gap(10.)
            .h(if option.is_some() { 52. } else { 38. })
            .cursor(Cursor::Pointer)
            .role("button")
            .key(format!("choose-project/{i}"))
            .label(name.to_owned())
            .on_press(move |s: &mut App| s.filter_project(key.clone()))
            .child(
                icon(
                    if current {
                        &icons::CIRCLE_CHECK
                    } else {
                        &icons::FOLDER
                    },
                    16.,
                )
                .color(if current {
                    k.c.text_base
                } else {
                    k.c.icon_faint
                }),
            );
        let mut title = col().grow(1.).min_w(0.).gap(2.).child(
            text(name.to_owned())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .truncate(),
        );
        if let Some(o) = &option {
            if o.path != "unknown" {
                title = title.child(
                    text(s.display_path(&o.path))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .truncate(),
                );
            }
            choose = choose.help(o.path.clone());
        }
        choose = choose.child(title);
        if let Some(o) = &option {
            choose = choose.child(
                text(o.count.to_string())
                    .font(k.ty.small_medium)
                    .color(k.c.text_muted),
            );
        }
        item = item.child(choose);
        if let Some(o) = option {
            let label = if o.pinned {
                "Unpin project"
            } else {
                "Pin project"
            };
            let pin = IconButton::new(if o.pinned {
                &glyphs::STAR_FILLED
            } else {
                &glyphs::STAR
            })
            .variant(IconButtonVariant::GhostMuted)
            .label(format!("{label} · {}", o.name))
            .help(label)
            .on_press(move |s: &mut App, tx: &mut Tx| {
                if !s.pinned_projects.remove(&o.path) {
                    s.pinned_projects.insert(o.path.clone());
                }
                s.save_view_settings();
                if let Some(p) = &mut s.project_picker {
                    let query = p.edit.text.clone();
                    if let Some(index) = project_options(s, &query)
                        .iter()
                        .position(|row| row.path == o.path)
                    {
                        let index = index + usize::from(query.trim().is_empty());
                        s.project_picker.as_mut().unwrap().selected = index;
                        tx.scroll_into_view(format!("project-choice/{index}"));
                    }
                }
            })
            .build(k)
            .key(format!("pin-project/{i}"));
            item = item.child(pin);
        }
        list = list.child(item);
    }
    Dialog::new("projects", "Projects")
        .header(false)
        .width(540.)
        .fit()
        .open(true)
        .body_padded(false)
        .on_close(|s: &mut App| s.project_picker = None)
        .child(search)
        .child(list)
        .child(
            text("↑ ↓   Navigate       ↩   Select       Esc   Close")
                .font(k.ty.small)
                .color(k.c.text_faint)
                .px(18.)
                .py(10.),
        )
        .build(k, layer);
}

pub fn project_bar(project: &str, items: &[SidebarItem], k: &Kit) -> El {
    let mut title = project_title(project);
    if matches!(items.first(), Some(SidebarItem::Session(_))) {
        title.push_str(&format!(" · {}", items.len()));
    }
    row()
        .w_full()
        .center_y()
        .gap(4.)
        .key("active-project")
        .radius(k.radius.md)
        .fill(k.c.surface_weak)
        .child(
            row()
                .grow(1.)
                .min_w(0.)
                .h(28.)
                .px(8.)
                .gap(6.)
                .center_y()
                .key("change-project")
                .role("button")
                .label(format!("Change project · {title}"))
                .help(project.to_owned())
                .cursor(Cursor::Pointer)
                .on_press(open_project_menu)
                .child(
                    text(title)
                        .font(k.ty.small_medium)
                        .color(k.c.text_base)
                        .truncate(),
                )
                .child(icon(&icons::CHEVRON_DOWN, 12.).color(k.c.icon_faint)),
        )
        .child(
            IconButton::new(&icons::CLOSE_SMALL)
                .control_size(ControlSize::Small)
                .variant(IconButtonVariant::GhostMuted)
                .label("Clear project filter")
                .help("Show all projects")
                .on_press(|s: &mut App| s.filter_project(None))
                .build(k)
                .key("clear-project"),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::SidebarMode;

    #[test]
    fn projects_scope_both_views_and_search_and_remember_pins() {
        let mut app = crate::demo_app(false);
        let options = project_options(&app, "acme-api");
        let project = options[0].path.clone();
        assert_eq!(options[0].name, "acme-api");
        assert!(!project_options(&app, "code/acme-api").is_empty());
        app.pinned_projects.insert(project.clone());
        assert_eq!(project_options(&app, "")[0].path, project);
        app.filter_project(Some(project.clone()));
        for mode in [SidebarMode::ByProject, SidebarMode::ByDate] {
            app.set_mode(mode);
            assert!(app.first_visible().is_some());
            for item in app.items() {
                if let SidebarItem::Session(key) = item {
                    assert_eq!(app.catalog.get(key).unwrap().project_key(), project);
                }
            }
        }
        app.open_palette();
        let hits = &app.palette.as_ref().unwrap().hits;
        assert!(!hits.is_empty());
        assert!(hits
            .iter()
            .all(|h| app.catalog.get(&h.key).unwrap().project_key() == project));
        let settings = app.settings.section("desktop");
        assert_eq!(settings["project_filter"], project);
        assert_eq!(settings["pinned_projects"][0], project);
        app.filter_project(None);
        assert!(app.project_filter.is_none());
    }
}
