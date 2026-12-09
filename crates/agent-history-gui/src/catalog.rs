//! The sidebar's model: every Top-level Session in scope, the Project it
//! belongs to, and the order rows are shown in.
//!
//! The shown order is frozen between re-sorts. New data updates rows in place
//! (title, time, Live dot) and appends unseen Sessions at the end of their
//! group; only `resort` moves rows, and the app calls it when the sidebar has
//! been idle for a while, so an active Session never jumps under the pointer.

use std::collections::{HashMap, HashSet};

use agent_history_lib::{
    AgentHistory, ConversationMeta, Harness, Project, ProjectResolver, SessionPreview, SessionScope,
};
use chrono::{Datelike, Local, TimeZone};

/// A Session written to this recently is Live.
pub const LIVE_WINDOW_MS: i64 = 30_000;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionKey {
    pub harness: Harness,
    pub id: String,
}

impl SessionKey {
    pub fn of(meta: &ConversationMeta) -> Self {
        Self {
            harness: meta.harness,
            id: meta.id.clone(),
        }
    }

    fn order_key(&self) -> (&'static str, &str) {
        (self.harness.badge(), &self.id)
    }

    pub fn row_key(&self) -> String {
        format!("session/{}/{}", self.harness.badge(), self.id)
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub meta: ConversationMeta,
    pub project: Project,
    pub title: String,
    pub activity_ms: i64,
}

impl Entry {
    pub fn key(&self) -> SessionKey {
        SessionKey::of(&self.meta)
    }

    pub fn is_live(&self, now_ms: i64) -> bool {
        now_ms - self.activity_ms < LIVE_WINDOW_MS
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarMode {
    ByProject,
    ByDate,
}

impl SidebarMode {
    pub fn setting(self) -> &'static str {
        match self {
            Self::ByProject => "project",
            Self::ByDate => "date",
        }
    }

    pub fn from_setting(value: &str) -> Self {
        if value == "date" {
            Self::ByDate
        } else {
            Self::ByProject
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarItem {
    Group {
        key: String,
        title: String,
        count: usize,
        collapsed: bool,
    },
    Session(SessionKey),
}

impl SidebarItem {
    pub fn key(&self) -> String {
        match self {
            Self::Group { key, .. } => format!("group/{key}"),
            Self::Session(session) => session.row_key(),
        }
    }
}

#[derive(Default)]
pub struct Catalog {
    entries: HashMap<SessionKey, Entry>,
    /// Shown order, most recent first; changes only in `resort` or `replace`.
    order: Vec<SessionKey>,
    /// Session order inside the shown order, per key, for stable grouping.
    rank: HashMap<SessionKey, usize>,
    loaded: bool,
}

impl Catalog {
    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn get(&self, key: &SessionKey) -> Option<&Entry> {
        self.entries.get(key)
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.order.iter().filter_map(|key| self.entries.get(key))
    }

    pub fn find_id(&self, harness: Harness, id: &str) -> Option<&Entry> {
        self.entries.get(&SessionKey {
            harness,
            id: id.to_string(),
        })
    }

    /// Takes a new listing. Rows already shown keep their place; new ones go
    /// after them until the next re-sort. Returns whether anything changed.
    pub fn merge(&mut self, fresh: Vec<Entry>) -> bool {
        let first_load = !self.loaded;
        self.loaded = true;
        let fresh_keys: HashSet<SessionKey> = fresh.iter().map(Entry::key).collect();
        let mut changed = first_load;
        let before = self.order.len();
        self.order.retain(|key| fresh_keys.contains(key));
        changed |= self.order.len() != before;
        let mut new_keys = Vec::new();
        for entry in fresh {
            let key = entry.key();
            match self.entries.get(&key) {
                Some(old) if same_row(old, &entry) => {}
                Some(_) => {
                    changed = true;
                    self.entries.insert(key, entry);
                }
                None => {
                    changed = true;
                    new_keys.push((entry.activity_ms, key.clone()));
                    self.entries.insert(key, entry);
                }
            }
        }
        self.entries.retain(|key, _| fresh_keys.contains(key));
        new_keys.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.order_key().cmp(&b.1.order_key()))
        });
        if first_load {
            self.order = new_keys.into_iter().map(|(_, key)| key).collect();
        } else {
            self.order.extend(new_keys.into_iter().map(|(_, key)| key));
        }
        self.rerank();
        changed
    }

    /// Whether `resort` would move any row.
    pub fn needs_resort(&self) -> bool {
        self.order.windows(2).any(|pair| {
            let (a, b) = (&self.entries[&pair[0]], &self.entries[&pair[1]]);
            a.activity_ms < b.activity_ms
        })
    }

    pub fn resort(&mut self) {
        let entries = &self.entries;
        self.order.sort_by(|a, b| {
            entries[b]
                .activity_ms
                .cmp(&entries[a].activity_ms)
                .then_with(|| a.order_key().cmp(&b.order_key()))
        });
        self.rerank();
    }

    fn rerank(&mut self) {
        self.rank = self
            .order
            .iter()
            .enumerate()
            .map(|(i, key)| (key.clone(), i))
            .collect();
    }

    /// The rows the sidebar shows, flattened with their group headers.
    pub fn items(
        &self,
        mode: SidebarMode,
        filter: Option<Harness>,
        collapsed: &HashSet<String>,
        now_ms: i64,
    ) -> Vec<SidebarItem> {
        let visible = self
            .entries()
            .filter(|entry| filter.is_none_or(|harness| entry.meta.harness == harness));
        let mut groups: Vec<(String, String, Vec<SessionKey>)> = Vec::new();
        let mut group_index: HashMap<String, usize> = HashMap::new();
        for entry in visible {
            let (key, title) = match mode {
                SidebarMode::ByProject => project_group(&entry.project),
                SidebarMode::ByDate => date_group(entry.activity_ms, now_ms),
            };
            let index = *group_index.entry(key.clone()).or_insert_with(|| {
                groups.push((key, title, Vec::new()));
                groups.len() - 1
            });
            groups[index].2.push(entry.key());
        }
        if mode == SidebarMode::ByDate {
            groups.sort_by_key(|(key, _, _)| DATE_GROUPS.iter().position(|(k, _)| k == key));
        }
        let mut items = Vec::new();
        for (key, title, sessions) in groups {
            let is_collapsed = collapsed.contains(&key);
            items.push(SidebarItem::Group {
                key,
                title,
                count: sessions.len(),
                collapsed: is_collapsed,
            });
            if !is_collapsed {
                items.extend(sessions.into_iter().map(SidebarItem::Session));
            }
        }
        items
    }

    /// The Session shown just before or after `current` in `items`.
    pub fn neighbour(
        items: &[SidebarItem],
        current: Option<&SessionKey>,
        forward: bool,
    ) -> Option<SessionKey> {
        let sessions: Vec<&SessionKey> = items
            .iter()
            .filter_map(|item| match item {
                SidebarItem::Session(key) => Some(key),
                SidebarItem::Group { .. } => None,
            })
            .collect();
        let position = current.and_then(|current| sessions.iter().position(|key| *key == current));
        let next = match (position, forward) {
            (None, _) => 0,
            (Some(i), true) => (i + 1).min(sessions.len().saturating_sub(1)),
            (Some(i), false) => i.saturating_sub(1),
        };
        sessions.get(next).map(|key| (*key).clone())
    }
}

fn same_row(a: &Entry, b: &Entry) -> bool {
    a.title == b.title
        && a.activity_ms == b.activity_ms
        && a.project == b.project
        && a.meta.file == b.meta.file
        && a.meta.git_branch == b.meta.git_branch
        && a.meta.model == b.meta.model
}

fn project_group(project: &Project) -> (String, String) {
    let key = match project.path() {
        Some(path) => path.display().to_string(),
        None => "unknown".to_string(),
    };
    (key, project.name())
}

const DATE_GROUPS: [(&str, &str); 5] = [
    ("today", "Today"),
    ("yesterday", "Yesterday"),
    ("week", "This week"),
    ("month", "This month"),
    ("earlier", "Earlier"),
];

fn date_group(activity_ms: i64, now_ms: i64) -> (String, String) {
    let day = |ms: i64| {
        Local
            .timestamp_millis_opt(ms)
            .single()
            .map(|t| t.date_naive())
    };
    let index = match (day(activity_ms), day(now_ms)) {
        (Some(then), Some(today)) => {
            let days = (today - then).num_days();
            if days <= 0 {
                0
            } else if days == 1 {
                1
            } else if days < 7 {
                2
            } else if then.year() == today.year() && then.month() == today.month() {
                3
            } else {
                4
            }
        }
        _ => 4,
    };
    let (key, title) = DATE_GROUPS[index];
    (key.to_string(), title.to_string())
}

/// Session previews by file, kept while the file's length and mtime stay.
#[derive(Default)]
pub struct PreviewCache {
    previews: HashMap<std::path::PathBuf, (Option<FileStamp>, SessionPreview)>,
}

type FileStamp = (u64, std::time::SystemTime);

fn file_stamp(path: &std::path::Path) -> Option<FileStamp> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

impl PreviewCache {
    /// Previews of `sessions`, reading only files that changed, on every core.
    fn previews(
        &mut self,
        history: &AgentHistory,
        sessions: &[ConversationMeta],
    ) -> Vec<SessionPreview> {
        let stamps: Vec<Option<FileStamp>> =
            sessions.iter().map(|meta| file_stamp(&meta.file)).collect();
        let stale: Vec<usize> = (0..sessions.len())
            .filter(|&i| {
                self.previews
                    .get(&sessions[i].file)
                    .is_none_or(|(stamp, _)| stamp.is_none() || *stamp != stamps[i])
            })
            .collect();
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let chunk = stale.len().div_ceil(threads).max(1);
        let fresh: Vec<(usize, SessionPreview)> = std::thread::scope(|scope| {
            let workers: Vec<_> = stale
                .chunks(chunk)
                .map(|indices| {
                    scope.spawn(move || {
                        indices
                            .iter()
                            .map(|&i| (i, history.preview(&sessions[i])))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            workers
                .into_iter()
                .flat_map(|worker| worker.join().unwrap_or_default())
                .collect()
        });
        for (i, preview) in fresh {
            self.previews
                .insert(sessions[i].file.clone(), (stamps[i], preview));
        }
        sessions
            .iter()
            .map(|meta| {
                self.previews
                    .get(&meta.file)
                    .map(|(_, preview)| preview.clone())
                    .unwrap_or_default()
            })
            .collect()
    }
}

/// Lists every Top-level Session in `scope` with its Project. Runs off the
/// UI thread: it reads file heads and tails and walks the filesystem for git roots.
pub fn load(
    history: &AgentHistory,
    resolver: &ProjectResolver,
    previews: &mut PreviewCache,
    scope: SessionScope,
) -> Vec<Entry> {
    let sessions = match scope {
        SessionScope::Live => history.list_sessions(None),
        SessionScope::Archive => history.list_archived_sessions(None),
    };
    let previews = previews.previews(history, &sessions);
    sessions
        .into_iter()
        .zip(previews)
        .map(|(meta, preview)| {
            let project = resolver.resolve(meta.path.as_deref());
            let activity_ms = preview.last_activity_ms.or(meta.created_at).unwrap_or(0);
            let title = match preview.first_prompt {
                Some(prompt) if meta.title().is_none() => single_line(&prompt, 120),
                _ => display_title(&meta),
            };
            Entry {
                meta,
                project,
                title,
                activity_ms,
            }
        })
        .collect()
}

pub fn display_title(meta: &ConversationMeta) -> String {
    let title = meta
        .title()
        .map(str::trim)
        .filter(|title| !title.is_empty());
    match title {
        Some(title) => single_line(title, 120),
        None => "Untitled session".to_string(),
    }
}

pub fn single_line(text: &str, max_chars: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        flat
    } else {
        let cut: String = flat.chars().take(max_chars).collect();
        format!("{}…", cut.trim_end())
    }
}

/// "now", "5m", "3h", "2d", "Mar 4".
pub fn relative_time(ms: i64, now_ms: i64) -> String {
    let seconds = (now_ms - ms).max(0) / 1000;
    match seconds {
        0..=59 => "now".to_string(),
        60..=3599 => format!("{}m", seconds / 60),
        3600..=86_399 => format!("{}h", seconds / 3600),
        86_400..=604_799 => format!("{}d", seconds / 86_400),
        _ => Local
            .timestamp_millis_opt(ms)
            .single()
            .map(|t| {
                let today = Local
                    .timestamp_millis_opt(now_ms)
                    .single()
                    .map(|n| n.year());
                if today == Some(t.year()) {
                    t.format("%b %-d").to_string()
                } else {
                    t.format("%b %Y").to_string()
                }
            })
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_history_lib::SessionKind;
    use std::path::PathBuf;

    fn entry(id: &str, project: &str, activity_ms: i64) -> Entry {
        Entry {
            meta: ConversationMeta {
                id: id.into(),
                harness: Harness::Claude,
                path: Some(project.into()),
                created_at: Some(activity_ms),
                updated_at: Some(activity_ms),
                file: PathBuf::from(format!("/{id}.jsonl")),
                summary: Some(id.into()),
                custom_title: None,
                git_branch: None,
                model: None,
                kind: SessionKind::File,
            },
            project: Project::Directory(PathBuf::from(project)),
            title: id.into(),
            activity_ms,
        }
    }

    fn shown(catalog: &Catalog) -> Vec<String> {
        catalog.entries().map(|e| e.meta.id.clone()).collect()
    }

    #[test]
    fn activity_does_not_move_rows_until_resort() {
        let mut catalog = Catalog::default();
        catalog.merge(vec![
            entry("a", "/p", 300),
            entry("b", "/p", 200),
            entry("c", "/q", 100),
        ]);
        assert_eq!(shown(&catalog), ["a", "b", "c"]);

        let changed = catalog.merge(vec![
            entry("a", "/p", 300),
            entry("b", "/p", 200),
            entry("c", "/q", 900),
        ]);
        assert!(changed);
        assert_eq!(
            shown(&catalog),
            ["a", "b", "c"],
            "c stays put while the sidebar is busy"
        );
        assert!(catalog.needs_resort());

        catalog.resort();
        assert_eq!(shown(&catalog), ["c", "a", "b"]);
        assert!(!catalog.needs_resort());
    }

    #[test]
    fn new_sessions_append_and_removed_ones_disappear() {
        let mut catalog = Catalog::default();
        catalog.merge(vec![entry("a", "/p", 300), entry("b", "/p", 200)]);
        catalog.merge(vec![entry("b", "/p", 200), entry("n", "/p", 999)]);
        assert_eq!(shown(&catalog), ["b", "n"]);
        assert!(
            !catalog.merge(vec![entry("b", "/p", 200), entry("n", "/p", 999)]),
            "same data is no change"
        );
    }

    #[test]
    fn items_group_by_project_and_collapse() {
        let mut catalog = Catalog::default();
        catalog.merge(vec![
            entry("a", "/p", 300),
            entry("c", "/q", 250),
            entry("b", "/p", 200),
        ]);
        let collapsed: HashSet<String> = ["/q".to_string()].into();
        let items = catalog.items(SidebarMode::ByProject, None, &collapsed, 1000);
        let keys: Vec<String> = items.iter().map(SidebarItem::key).collect();
        assert_eq!(
            keys,
            ["group//p", "session/CC/a", "session/CC/b", "group//q"]
        );
        assert_eq!(
            Catalog::neighbour(
                &items,
                Some(&SessionKey {
                    harness: Harness::Claude,
                    id: "a".into()
                }),
                true
            ),
            Some(SessionKey {
                harness: Harness::Claude,
                id: "b".into()
            })
        );
    }

    #[test]
    fn relative_times_read_short() {
        assert_eq!(relative_time(1_000, 31_000), "now");
        assert_eq!(relative_time(0, 5 * 60_000), "5m");
        assert_eq!(relative_time(0, 3 * 3_600_000), "3h");
        assert_eq!(single_line("a\n  b   c", 3), "a b…");
    }

    #[test]
    #[ignore = "reads the real history under $HOME"]
    fn loading_the_real_catalog() {
        let history = AgentHistory::new();
        for harness in Harness::all() {
            let started = std::time::Instant::now();
            let n = history.list_sessions(Some(*harness)).len();
            println!("{}: {n} in {:?}", harness.label(), started.elapsed());
        }
        let resolver = ProjectResolver::new();
        let mut previews = PreviewCache::default();
        let started = std::time::Instant::now();
        let entries = load(&history, &resolver, &mut previews, SessionScope::Live);
        let first = started.elapsed();
        let started = std::time::Instant::now();
        let again = load(&history, &resolver, &mut previews, SessionScope::Live);
        let second = started.elapsed();
        let untitled = entries
            .iter()
            .filter(|e| e.title == "Untitled session")
            .count();
        println!(
            "{} sessions: first load {first:?}, cached load {second:?}, untitled {untitled}",
            entries.len()
        );
        assert_eq!(entries.len(), again.len());
    }
}
