//! Labels in the window: which Sessions have which, the sidebar's label
//! filter, the label picker and `label:` in search.

use agent_history_lib::{label_name, Label, LabelBook, LabelColor};
use rune::TextEdit;

use crate::catalog::{Entry, SessionKey};
use crate::state::{App, Dialog};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelMatch {
    Any,
    All,
}

impl LabelMatch {
    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "Any of",
            Self::All => "All of",
        }
    }

    pub fn setting(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::All => "all",
        }
    }

    pub fn from_setting(value: &str) -> Self {
        match value {
            "all" => Self::All,
            _ => Self::Any,
        }
    }
}

/// Which Labels the sidebar shows Sessions of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelFilter {
    pub names: Vec<String>,
    pub matching: LabelMatch,
}

impl LabelFilter {
    pub fn is_active(&self) -> bool {
        !self.names.is_empty()
    }

    pub fn keeps(&self, book: &LabelBook, entry: &Entry) -> bool {
        keeps(&self.names, self.matching, book, entry)
    }
}

fn keeps(names: &[String], matching: LabelMatch, book: &LabelBook, entry: &Entry) -> bool {
    let has = |name: &String| book.has(entry.meta.harness, &entry.meta.id, name);
    match matching {
        _ if names.is_empty() => true,
        LabelMatch::Any => names.iter().any(has),
        LabelMatch::All => names.iter().all(has),
    }
}

/// The label picker for one Session: type to narrow the Labels or name a
/// new one.
pub struct LabelPicker {
    pub key: SessionKey,
    pub edit: TextEdit,
    pub selected: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerOption {
    Label { label: Label, checked: bool },
    Create(String),
}

/// A search query split into its `label:` filters and the words to search.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaletteQuery {
    pub labels: Vec<String>,
    pub text: String,
    /// The `label:` word being typed at the end, to suggest Labels for.
    pub partial: Option<String>,
}

const LABEL_PREFIX: &str = "label:";

impl PaletteQuery {
    pub fn parse(query: &str) -> Self {
        let words: Vec<&str> = query.split_whitespace().collect();
        let typing_last = !query.ends_with(char::is_whitespace);
        let mut parsed = Self::default();
        let mut text = Vec::new();
        for (i, word) in words.iter().enumerate() {
            let Some(rest) = strip_prefix_ignore_case(word, LABEL_PREFIX) else {
                text.push(*word);
                continue;
            };
            if typing_last && i + 1 == words.len() {
                parsed.partial = Some(rest.to_lowercase());
            }
            if let Some(name) = label_name(rest) {
                parsed.labels.push(name);
            }
        }
        parsed.text = text.join(" ");
        parsed
    }

    /// The query with the `label:` word being typed completed to `name`.
    pub fn complete(query: &str, name: &str) -> String {
        let keep = query
            .trim_end()
            .rsplit_once(char::is_whitespace)
            .map(|(before, _)| format!("{before} "))
            .unwrap_or_default();
        format!("{keep}{LABEL_PREFIX}{name} ")
    }

    /// Whether `entry` has the Labels the query asks for; while a Label name
    /// is still being typed it only narrows once it names a Label.
    pub fn keeps(&self, book: &LabelBook, entry: &Entry) -> bool {
        let names: Vec<String> = self
            .labels
            .iter()
            .filter(|name| book.label(name).is_some())
            .cloned()
            .collect();
        keeps(&names, LabelMatch::All, book, entry)
    }
}

fn strip_prefix_ignore_case<'a>(word: &'a str, prefix: &str) -> Option<&'a str> {
    let head = word.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &word[prefix.len()..])
}

impl App {
    /// Completes the `label:` word being typed in search to `name`.
    pub fn complete_palette_label(&mut self, name: &str) {
        let Some(palette) = &mut self.palette else {
            return;
        };
        palette.edit = TextEdit::new(PaletteQuery::complete(&palette.edit.text, name));
        palette.edit.focused = true;
        self.update_palette();
    }

    pub fn session_labels(&self, key: &SessionKey) -> Vec<&Label> {
        self.labels.of(key.harness, &key.id)
    }

    /// How many Sessions in the list have the Label.
    pub fn label_count(&self, name: &str) -> usize {
        self.label_counts.get(name).copied().unwrap_or_default()
    }

    /// Takes a fresh read of the Labels file; Labels deleted elsewhere leave
    /// the filter. Returns whether anything changed.
    pub fn set_labels(&mut self, book: LabelBook) -> bool {
        if book == self.labels {
            return false;
        }
        self.labels = book;
        let before = self.label_filter.names.len();
        let labels = &self.labels;
        self.label_filter
            .names
            .retain(|name| labels.label(name).is_some());
        if self.label_filter.names.len() != before {
            self.save_view_settings();
        }
        true
    }

    fn reload_labels(&mut self) {
        let book = self.history().labels().read();
        self.set_labels(book);
        self.rebuild_items();
    }

    pub fn toggle_label(&mut self, key: &SessionKey, name: &str) {
        let labelled = !self.labels.has(key.harness, &key.id, name);
        self.set_label(key, name, labelled);
    }

    pub fn set_label(&mut self, key: &SessionKey, name: &str, labelled: bool) {
        match self
            .history()
            .labels()
            .set(key.harness, &key.id, name, labelled)
        {
            Ok(()) => self.reload_labels(),
            Err(error) => self.toast("Couldn't change the label", Some(error.to_string()), true),
        }
    }

    // ----- picker -----

    pub fn open_label_picker(&mut self, key: &SessionKey) {
        let mut edit = TextEdit::new("");
        edit.focused = true;
        self.label_picker = Some(LabelPicker {
            key: key.clone(),
            edit,
            selected: 0,
        });
    }

    pub fn picker_options(&self) -> Vec<PickerOption> {
        let Some(picker) = &self.label_picker else {
            return Vec::new();
        };
        let typed = label_name(&picker.edit.text);
        let mut options: Vec<PickerOption> = self
            .labels
            .labels()
            .iter()
            .filter(|label| {
                typed
                    .as_ref()
                    .is_none_or(|t| label.name.contains(t.as_str()))
            })
            .map(|label| PickerOption::Label {
                checked: self
                    .labels
                    .has(picker.key.harness, &picker.key.id, &label.name),
                label: label.clone(),
            })
            .collect();
        if let Some(typed) = typed {
            if self.labels.label(&typed).is_none() {
                options.push(PickerOption::Create(typed));
            }
        }
        options
    }

    pub fn picker_typed(&mut self) {
        if let Some(picker) = &mut self.label_picker {
            picker.selected = 0;
        }
    }

    pub fn move_picker_selection(&mut self, forward: bool) {
        let count = self.picker_options().len();
        let Some(picker) = &mut self.label_picker else {
            return;
        };
        if count == 0 {
            return;
        }
        picker.selected = if forward {
            (picker.selected + 1) % count
        } else {
            (picker.selected + count - 1) % count
        };
    }

    /// Ticks or unticks a Label, or creates one and gives it to the Session.
    pub fn pick_label_option(&mut self, index: usize) {
        let Some(key) = self.label_picker.as_ref().map(|p| p.key.clone()) else {
            return;
        };
        let Some(option) = self.picker_options().into_iter().nth(index) else {
            return;
        };
        match option {
            PickerOption::Label { label, checked } => self.set_label(&key, &label.name, !checked),
            PickerOption::Create(name) => {
                self.set_label(&key, &name, true);
                if let Some(picker) = &mut self.label_picker {
                    picker.edit = TextEdit::new("");
                    picker.edit.focused = true;
                }
            }
        }
        let last = self.picker_options().len().saturating_sub(1);
        if let Some(picker) = &mut self.label_picker {
            picker.selected = index.min(last);
        }
    }

    // ----- sidebar filter -----

    pub fn toggle_label_filter(&mut self, name: &str) {
        let names = &mut self.label_filter.names;
        match names.iter().position(|n| n == name) {
            Some(at) => {
                names.remove(at);
            }
            None => names.push(name.to_string()),
        }
        self.filter_changed();
    }

    pub fn clear_label_filter(&mut self) {
        self.label_filter.names.clear();
        self.filter_changed();
    }

    pub fn toggle_label_match(&mut self) {
        self.label_filter.matching = match self.label_filter.matching {
            LabelMatch::Any => LabelMatch::All,
            LabelMatch::All => LabelMatch::Any,
        };
        self.filter_changed();
    }

    pub fn toggle_labels_section(&mut self) {
        self.labels_open = !self.labels_open;
        self.save_view_settings();
    }

    fn filter_changed(&mut self) {
        self.rebuild_items();
        self.save_view_settings();
        let gone = self
            .selected
            .as_ref()
            .is_some_and(|key| !self.items().iter().any(|item| item.is_session(key)));
        if gone {
            if let Some(first) = self.first_visible() {
                self.select(first);
            }
        }
    }

    // ----- managing Labels -----

    pub(crate) fn label_edits(&self) -> Vec<(String, TextEdit)> {
        self.labels
            .labels()
            .iter()
            .map(|label| (label.name.clone(), TextEdit::new(label.name.clone())))
            .collect()
    }

    fn refresh_settings_labels(&mut self) {
        let edits = self.label_edits();
        if let Some(Dialog::Settings(form)) = &mut self.dialog {
            form.labels = edits;
            form.confirm_delete = None;
        }
    }

    /// Renames the Label to what its Settings field says, if that changed.
    pub fn commit_label_name(&mut self, name: &str) {
        let Some(Dialog::Settings(form)) = &self.dialog else {
            return;
        };
        let Some(typed) = form
            .labels
            .iter()
            .find(|(stored, _)| stored == name)
            .map(|(_, edit)| edit.text.clone())
        else {
            return;
        };
        match label_name(&typed) {
            Some(new) if new != name => self.rename_label(name, &new),
            _ => {}
        }
        self.refresh_settings_labels();
    }

    /// Renames every Label whose Settings field was edited but not yet
    /// submitted, as Settings closes.
    pub fn commit_label_names(&mut self) {
        let Some(Dialog::Settings(form)) = &self.dialog else {
            return;
        };
        let names: Vec<String> = form.labels.iter().map(|(name, _)| name.clone()).collect();
        for name in names {
            self.commit_label_name(&name);
        }
    }

    pub fn ask_delete_label(&mut self, name: Option<&str>) {
        if let Some(Dialog::Settings(form)) = &mut self.dialog {
            form.confirm_delete = name.map(str::to_string);
        }
    }

    pub fn rename_label(&mut self, from: &str, to: &str) {
        match self.history().labels().rename(from, to) {
            Ok(label) => {
                for name in &mut self.label_filter.names {
                    if name == from {
                        *name = label.name.clone();
                    }
                }
                self.label_filter.names.dedup();
                self.reload_labels();
                self.save_view_settings();
            }
            Err(error) => self.toast("Couldn't rename the label", Some(error.to_string()), true),
        }
    }

    pub fn recolor_label(&mut self, name: &str, color: LabelColor) {
        match self.history().labels().recolor(name, color) {
            Ok(()) => {
                self.reload_labels();
                self.refresh_settings_labels();
            }
            Err(error) => self.toast("Couldn't recolour the label", Some(error.to_string()), true),
        }
    }

    pub fn delete_label(&mut self, name: &str) {
        match self.history().labels().delete(name) {
            Ok(()) => {
                self.reload_labels();
                self.refresh_settings_labels();
            }
            Err(error) => self.toast("Couldn't delete the label", Some(error.to_string()), true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::SidebarItem;
    use rune::Runtime;

    fn demo() -> Runtime<App> {
        rune::App::new(crate::spec(|| crate::demo_app(false)))
            .headless_runtime((1280.0, 820.0), rune::Env::new(true, 1.0))
    }

    fn key_titled(rt: &Runtime<App>, title: &str) -> SessionKey {
        rt.state
            .catalog
            .entries()
            .find(|entry| entry.title.contains(title))
            .map(|entry| entry.key())
            .unwrap_or_else(|| panic!("no demo session titled {title:?}"))
    }

    fn listed(rt: &Runtime<App>) -> Vec<String> {
        rt.state
            .items()
            .iter()
            .filter_map(|item| match item {
                SidebarItem::Session(key) => rt.state.catalog.get(key).map(|e| e.title.clone()),
                SidebarItem::Group { .. } => None,
            })
            .collect()
    }

    fn type_in_picker(rt: &mut Runtime<App>, text: &str) {
        let text = text.to_string();
        rt.update(move |s, _| {
            let picker = s.label_picker.as_mut().expect("the picker is open");
            picker.edit = TextEdit::new(text);
            s.picker_typed();
        });
    }

    fn label(rt: &mut Runtime<App>, title: &str, names: &[&str]) {
        let key = key_titled(rt, title);
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        rt.update(move |s, _| {
            for name in &names {
                s.set_label(&key, name, true);
            }
        });
    }

    #[test]
    fn the_picker_creates_ticks_and_unticks_labels() {
        let mut rt = demo();
        let key = key_titled(&rt, "Retry billing client");
        let opened = key.clone();
        rt.update(move |s, _| s.open_label_picker(&opened));
        assert!(rt.state.picker_options().is_empty(), "no Labels yet");

        type_in_picker(&mut rt, "Needs Review");
        assert_eq!(
            rt.state.picker_options(),
            [PickerOption::Create("needs-review".into())]
        );
        rt.update(|s, _| s.pick_label_option(0));
        let names = |rt: &Runtime<App>| -> Vec<String> {
            rt.state
                .session_labels(&key)
                .iter()
                .map(|l| l.name.clone())
                .collect()
        };
        assert_eq!(names(&rt), ["needs-review"]);
        assert_eq!(
            rt.state.label_picker.as_ref().unwrap().edit.text,
            "",
            "ready for the next one"
        );

        type_in_picker(&mut rt, "rev");
        assert!(matches!(
            rt.state.picker_options().as_slice(),
            [
                PickerOption::Label { checked: true, .. },
                PickerOption::Create(_)
            ]
        ));
        rt.update(|s, _| s.pick_label_option(0));
        assert!(names(&rt).is_empty(), "ticking again takes it off");
        let stored = stored_labels(&rt);
        assert!(stored.label("needs-review").is_some(), "the Label stays");
    }

    fn stored_labels(rt: &Runtime<App>) -> LabelBook {
        agent_history_lib::AgentHistory::with_roots(rt.state.roots.clone())
            .labels()
            .read()
    }

    #[test]
    fn the_sidebar_filters_by_any_or_all_labels_and_remembers_it() {
        let mut rt = demo();
        label(&mut rt, "Retry billing client", &["bug", "follow-up"]);
        label(&mut rt, "Fix flaky webhook", &["bug"]);
        label(&mut rt, "Typed routes migration", &["follow-up"]);
        let everything = listed(&rt).len();
        assert_eq!(rt.state.label_count("bug"), 2);

        rt.update(|s, _| s.toggle_label_filter("bug"));
        let mut shown = listed(&rt);
        shown.sort();
        assert_eq!(
            shown,
            [
                "Fix flaky webhook signature test",
                "Retry billing client on 503"
            ]
        );
        rt.update(|s, _| s.toggle_label_filter("follow-up"));
        assert_eq!(listed(&rt).len(), 3, "any of bug or follow-up");
        rt.update(|s, _| s.toggle_label_match());
        assert_eq!(listed(&rt), ["Retry billing client on 503"], "all of them");
        let selected = rt.state.selected.clone().expect("a row is open");
        assert_eq!(
            rt.state.catalog.get(&selected).unwrap().title,
            "Retry billing client on 503",
            "the open session moved to one still listed"
        );

        let settings = rt.state.settings.section("desktop");
        assert_eq!(
            settings.get("label_filter"),
            Some(&serde_json::json!(["bug", "follow-up"]))
        );
        assert_eq!(settings.get("label_match"), Some(&serde_json::json!("all")));

        rt.update(|s, _| s.clear_label_filter());
        assert_eq!(listed(&rt).len(), everything);
    }

    #[test]
    fn the_session_menu_ticks_labels_and_offers_a_new_one() {
        let mut rt = demo();
        label(&mut rt, "Fix flaky webhook", &["bug"]);
        label(&mut rt, "Retry billing client", &["ci"]);
        let key = key_titled(&rt, "Fix flaky webhook");
        let menu = crate::actions::session_menu_for_tests(&rt.state, &key);
        assert_eq!(menu.find("label:bug").map(|i| i.is_checked()), Some(true));
        assert_eq!(menu.find("label:ci").map(|i| i.is_checked()), Some(false));
        assert!(menu.find("labels").is_some(), "New label…");

        let picked = key.clone();
        rt.update(move |s, tx| crate::actions::perform(s, &picked, "label:ci", tx));
        assert!(rt.state.labels.has(key.harness, &key.id, "ci"));
        let opened = key.clone();
        rt.update(move |s, tx| crate::actions::perform(s, &opened, "labels", tx));
        assert_eq!(rt.state.label_picker.as_ref().map(|p| &p.key), Some(&key));
    }

    #[test]
    fn search_narrows_by_label_and_completes_label_names() {
        let mut rt = demo();
        label(&mut rt, "Retry billing client", &["bug", "follow-up"]);
        label(&mut rt, "Fix flaky retry test", &["ci"]);
        let search = |rt: &mut Runtime<App>, query: &str| {
            let query = query.to_string();
            rt.update(move |s, _| {
                s.open_palette();
                s.palette.as_mut().unwrap().edit = TextEdit::new(query);
                s.update_palette();
            });
        };
        let hits = |rt: &Runtime<App>| -> Vec<String> {
            let palette = rt.state.palette.as_ref().unwrap();
            palette
                .hits
                .iter()
                .filter_map(|hit| rt.state.catalog.get(&hit.key).map(|e| e.title.clone()))
                .collect()
        };

        search(&mut rt, "retry");
        assert_eq!(hits(&rt).len(), 2);
        search(&mut rt, "retry label:bug ");
        assert_eq!(hits(&rt), ["Retry billing client on 503"]);

        search(&mut rt, "label:fo");
        assert_eq!(
            rt.state.palette.as_ref().unwrap().suggestions,
            ["follow-up"]
        );
        rt.update(|s, _| s.complete_palette_label("follow-up"));
        assert_eq!(
            rt.state.palette.as_ref().unwrap().edit.text,
            "label:follow-up "
        );
        assert_eq!(hits(&rt), ["Retry billing client on 503"]);
    }

    #[test]
    fn search_finds_a_session_by_a_piece_of_its_id() {
        let mut rt = demo();
        let id = rt
            .state
            .catalog
            .entries()
            .find(|entry| entry.title.contains("Retry billing client"))
            .map(|entry| entry.meta.id.clone())
            .expect("demo session");
        let fragment = id[id.len() - 12..].to_uppercase();
        rt.update(move |s, _| {
            s.open_palette();
            s.palette.as_mut().unwrap().edit = TextEdit::new(fragment);
            s.update_palette();
        });
        let palette = rt.state.palette.as_ref().unwrap();
        let first = palette.hits.first().expect("a hit");
        assert_eq!(first.key.id, id, "the session with that id comes first");
    }

    #[test]
    fn settings_rename_recolour_and_delete_labels_everywhere() {
        let mut rt = demo();
        label(&mut rt, "Retry billing client", &["bugs"]);
        label(&mut rt, "Fix flaky webhook", &["bugs", "ci"]);
        rt.update(|s, _| {
            s.toggle_label_filter("bugs");
            s.open_settings();
        });
        rt.update(|s, _| {
            if let Some(Dialog::Settings(form)) = &mut s.dialog {
                let (_, edit) = form.labels.iter_mut().find(|(n, _)| n == "bugs").unwrap();
                *edit = TextEdit::new("Bug");
            }
            s.commit_label_name("bugs");
        });
        assert_eq!(rt.state.label_filter.names, ["bug"], "the filter follows");
        assert_eq!(rt.state.label_count("bug"), 2);

        rt.update(|s, _| s.recolor_label("bug", LabelColor::Pink));
        assert_eq!(
            rt.state.labels.label("bug").unwrap().color,
            LabelColor::Pink
        );

        rt.update(|s, _| {
            s.ask_delete_label(Some("bug"));
            s.delete_label("bug");
        });
        assert!(rt.state.labels.label("bug").is_none());
        assert!(
            !rt.state.label_filter.is_active(),
            "the filter lets go of it"
        );
        let Some(Dialog::Settings(form)) = &rt.state.dialog else {
            panic!("Settings stays open");
        };
        assert_eq!(form.labels.len(), 1);
        assert_eq!(form.confirm_delete, None);
        assert!(listed(&rt).len() > 2, "the sessions stay");
    }

    #[test]
    fn labels_set_by_another_frontend_show_up() {
        let mut rt = demo();
        let key = key_titled(&rt, "Document the public API");
        agent_history_lib::AgentHistory::with_roots(rt.state.roots.clone())
            .labels()
            .set(key.harness, &key.id, "docs", true)
            .unwrap();
        rt.update(|s, _| s.reload_catalog_now());
        assert_eq!(rt.state.session_labels(&key)[0].name, "docs");
        assert_eq!(rt.state.label_count("docs"), 1);
    }

    #[test]
    fn label_words_become_filters_and_the_rest_is_searched() {
        let parsed = PaletteQuery::parse("retry label:Bug  webhook label:ci ");
        assert_eq!(parsed.labels, ["bug", "ci"]);
        assert_eq!(parsed.text, "retry webhook");
        assert_eq!(parsed.partial, None, "the last word is finished");

        let typing = PaletteQuery::parse("retry label:fo");
        assert_eq!(typing.partial.as_deref(), Some("fo"));
        assert_eq!(typing.text, "retry");
        assert_eq!(PaletteQuery::parse("label:").partial.as_deref(), Some(""));
    }

    #[test]
    fn completing_replaces_the_word_being_typed() {
        assert_eq!(
            PaletteQuery::complete("retry label:fo", "follow-up"),
            "retry label:follow-up "
        );
        assert_eq!(PaletteQuery::complete("label:", "bug"), "label:bug ");
    }
}
