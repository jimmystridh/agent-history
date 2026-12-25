use std::path::Path;

use agent_history_lib::{
    label_name, AgentHistory, ConversationMeta, Harness, LabelBook, Project, ProjectResolver,
    SessionIndexCache, SessionPreview,
};
use anyhow::Result;
use clap::{Args, ValueEnum};

use crate::models::{ConversationItem, ConversationListOutput};

#[derive(Debug, Args)]
pub struct ListArgs {
    #[command(flatten)]
    pub selection: Selection,

    /// Order by last activity or by when the session started
    #[arg(long, value_enum, default_value_t = SortOrder::Updated)]
    pub sort: SortOrder,

    /// Group the sessions by project
    #[arg(short = 'g', long)]
    pub by_project: bool,
}

/// Which Sessions a command looks at, shared by `list` and `search`.
#[derive(Debug, Args, Default)]
pub struct Selection {
    /// Include archived conversations (Claude Code, Codex, Antigravity)
    #[arg(short, long)]
    pub archived: bool,

    /// Only starred conversations
    #[arg(short, long)]
    pub starred: bool,

    /// Only conversations with this label; repeat to require several
    #[arg(short, long, value_name = "NAME")]
    pub label: Vec<String>,

    /// With several --label: having any one of them is enough
    #[arg(long, requires = "label")]
    pub any: bool,

    /// Only conversations in this project: its name, or a path inside it
    #[arg(short, long, value_name = "NAME|PATH")]
    pub project: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum SortOrder {
    /// Most recently active first
    #[default]
    Updated,
    /// Most recently started first
    Created,
}

/// A selected Session, before its file is read for what lists show about it.
pub struct Picked {
    pub meta: ConversationMeta,
    pub archived: bool,
    pub project: Project,
}

/// A selected Session with what lists and search results show about it.
pub struct Listed {
    pub meta: ConversationMeta,
    pub archived: bool,
    pub preview: SessionPreview,
    pub project: Project,
}

impl Listed {
    pub fn activity_ms(&self) -> Option<i64> {
        activity_ms(&self.meta, &self.preview)
    }

    fn time(&self, order: SortOrder) -> Option<i64> {
        match order {
            SortOrder::Updated => self.activity_ms(),
            SortOrder::Created => self.meta.created_at,
        }
    }
}

pub fn activity_ms(meta: &ConversationMeta, preview: &SessionPreview) -> Option<i64> {
    preview
        .last_activity_ms
        .or(meta.updated_at)
        .or(meta.created_at)
}

/// The Top-level Sessions of `harness` (or every Harness) that `selection`
/// picks, in no particular order.
pub fn pick(
    history: &AgentHistory,
    harness: Option<Harness>,
    selection: &Selection,
) -> Vec<Picked> {
    let stars = history.stars().read();
    let labels = history.labels().read();
    let wanted: Vec<String> = selection
        .label
        .iter()
        .filter_map(|l| label_name(l))
        .collect();
    let resolver = ProjectResolver::new();
    let project = selection
        .project
        .as_deref()
        .map(|wanted| WantedProject::parse(wanted, &resolver));

    let mut sessions: Vec<(ConversationMeta, bool)> = history
        .list_sessions(harness)
        .into_iter()
        .map(|meta| (meta, false))
        .collect();
    if selection.archived {
        sessions.extend(
            history
                .list_archived_sessions(harness)
                .into_iter()
                .map(|meta| (meta, true)),
        );
    }
    sessions
        .into_iter()
        .filter(|(meta, _)| !selection.starred || stars.contains(&(meta.harness, meta.id.clone())))
        .filter(|(meta, _)| has_labels(&labels, meta, &wanted, selection.any))
        .map(|(meta, archived)| {
            let project = resolver.resolve(meta.path.as_deref());
            Picked {
                meta,
                archived,
                project,
            }
        })
        .filter(|picked| {
            project
                .as_ref()
                .is_none_or(|wanted| wanted.matches(&picked.project))
        })
        .collect()
}

/// The Sessions [`pick`] finds, each with its preview, which reads the start
/// and end of every one of their files.
fn select(history: &AgentHistory, harness: Option<Harness>, selection: &Selection) -> Vec<Listed> {
    let picked = pick(history, harness, selection);
    let metas: Vec<&ConversationMeta> = picked.iter().map(|picked| &picked.meta).collect();
    let previews = history.previews(&metas);
    picked
        .into_iter()
        .zip(previews)
        .map(|(picked, preview)| Listed {
            meta: picked.meta,
            archived: picked.archived,
            preview,
            project: picked.project,
        })
        .collect()
}

fn has_labels(book: &LabelBook, meta: &ConversationMeta, wanted: &[String], any: bool) -> bool {
    if wanted.is_empty() {
        return true;
    }
    let has = |name: &String| book.has(meta.harness, &meta.id, name);
    if any {
        wanted.iter().any(has)
    } else {
        wanted.iter().all(has)
    }
}

enum WantedProject {
    Is(Project),
    Named(String),
}

impl WantedProject {
    /// An existing path means the Project it lies in; anything else is a
    /// Project name.
    fn parse(wanted: &str, resolver: &ProjectResolver) -> Self {
        match Path::new(wanted).canonicalize() {
            Ok(path) => Self::Is(resolver.resolve(path.to_str())),
            Err(_) => Self::Named(wanted.to_lowercase()),
        }
    }

    fn matches(&self, project: &Project) -> bool {
        match self {
            Self::Is(wanted) => wanted == project,
            Self::Named(name) => project.name().to_lowercase() == *name,
        }
    }
}

pub fn item(
    listed: &Listed,
    cache: &mut SessionIndexCache,
    stars: &std::collections::HashSet<(Harness, String)>,
    labels: &LabelBook,
) -> ConversationItem {
    let conv = &listed.meta;
    let index_entry = cache.find_entry_for_session(&conv.file);
    ConversationItem {
        id: conv.id.clone(),
        harness: conv.harness,
        title: super::title_of(conv, &listed.preview),
        path: conv.path.clone(),
        summary: conv.summary.clone(),
        custom_title: conv
            .custom_title
            .clone()
            .or_else(|| index_entry.as_ref().and_then(|e| e.custom_title.clone()))
            .or_else(|| listed.preview.title.clone()),
        first_prompt: index_entry
            .as_ref()
            .and_then(|e| e.first_prompt.clone())
            .or_else(|| listed.preview.first_prompt.clone()),
        git_branch: index_entry.as_ref().and_then(|e| e.git_branch.clone()),
        created_at: conv.created_at,
        updated_at: listed.activity_ms(),
        project: listed.project.name(),
        project_path: listed.project.path().map(|path| path.display().to_string()),
        archived: listed.archived,
        is_mission: conv.kind.is_factory_mission(),
        starred: stars.contains(&(conv.harness, conv.id.clone())),
        labels: labels
            .of(conv.harness, &conv.id)
            .into_iter()
            .map(|label| label.name.clone())
            .collect(),
    }
}

pub fn execute(
    history: &AgentHistory,
    filter: Option<Harness>,
    args: &ListArgs,
) -> Result<ConversationListOutput> {
    let mut listed = select(history, filter, &args.selection);
    listed.sort_by_key(|listed| std::cmp::Reverse(listed.time(args.sort)));
    if args.by_project {
        group_by_project(&mut listed);
    }

    let mut cache = SessionIndexCache::new();
    let stars = history.stars().read();
    let labels = history.labels().read();
    let conversations: Vec<ConversationItem> = listed
        .iter()
        .map(|listed| item(listed, &mut cache, &stars, &labels))
        .collect();
    Ok(ConversationListOutput {
        total: conversations.len(),
        by_project: args.by_project,
        conversations,
    })
}

/// Puts each Project's Sessions together, keeping their order; Projects
/// come in the order of their first Session.
fn group_by_project(listed: &mut [Listed]) {
    let mut rank = std::collections::HashMap::new();
    for (position, listed) in listed.iter().enumerate() {
        rank.entry(listed.project.clone()).or_insert(position);
    }
    listed.sort_by_key(|listed| rank[&listed.project]);
}

#[cfg(test)]
mod tests {
    use agent_history_lib::fixtures::build_fixture_home;

    use super::*;

    fn history(home: &Path) -> AgentHistory {
        AgentHistory::with_roots(build_fixture_home(home, 1_790_000_000_000).unwrap())
    }

    fn list(history: &AgentHistory, args: ListArgs) -> Vec<ConversationItem> {
        execute(history, None, &args).unwrap().conversations
    }

    fn args(selection: Selection) -> ListArgs {
        ListArgs {
            selection,
            sort: SortOrder::Updated,
            by_project: false,
        }
    }

    #[test]
    fn sorts_by_last_activity_or_by_start() {
        let home = tempfile::tempdir().unwrap();
        let history = history(home.path());
        let updated = list(&history, args(Selection::default()));
        assert!(updated
            .windows(2)
            .all(|pair| pair[0].updated_at >= pair[1].updated_at));

        let mut created_args = args(Selection::default());
        created_args.sort = SortOrder::Created;
        let created = list(&history, created_args);
        assert!(created
            .windows(2)
            .all(|pair| pair[0].created_at >= pair[1].created_at));
        assert_eq!(updated.len(), created.len());
    }

    #[test]
    fn groups_sessions_by_project_and_filters_to_one() {
        let home = tempfile::tempdir().unwrap();
        let history = history(home.path());
        let mut grouped = args(Selection::default());
        grouped.by_project = true;
        let items = list(&history, grouped);
        let mut seen = Vec::new();
        for item in &items {
            if seen.last() != Some(&item.project) {
                assert!(
                    !seen.contains(&item.project),
                    "{} appears in two groups",
                    item.project
                );
                seen.push(item.project.clone());
            }
        }
        assert!(seen.len() > 1, "the fixtures span several projects");

        let name = seen[0].clone();
        let only = list(
            &history,
            args(Selection {
                project: Some(name.to_uppercase()),
                ..Selection::default()
            }),
        );
        assert!(!only.is_empty());
        assert!(only.iter().all(|item| item.project == name));

        let path = items[0].project_path.clone().expect("a real directory");
        std::fs::create_dir_all(&path).unwrap();
        let by_path = list(
            &history,
            args(Selection {
                project: Some(path),
                ..Selection::default()
            }),
        );
        assert_eq!(
            by_path.iter().map(|i| &i.id).collect::<Vec<_>>(),
            only.iter().map(|i| &i.id).collect::<Vec<_>>()
        );
    }

    #[test]
    fn any_of_several_labels_widens_the_filter() {
        let home = tempfile::tempdir().unwrap();
        let history = history(home.path());
        let sessions = history.list_sessions(None);
        let labels = history.labels();
        labels
            .set(sessions[0].harness, &sessions[0].id, "bug", true)
            .unwrap();
        labels
            .set(sessions[1].harness, &sessions[1].id, "ci", true)
            .unwrap();
        let with = |any: bool| {
            list(
                &history,
                args(Selection {
                    label: vec!["bug".into(), "ci".into()],
                    any,
                    ..Selection::default()
                }),
            )
            .len()
        };
        assert_eq!(with(false), 0);
        assert_eq!(with(true), 2);
    }
}
