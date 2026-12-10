use agent_history_lib::{label_name, AgentHistory, LabelColor};
use anyhow::{anyhow, Result};
use clap::{Args, Subcommand, ValueEnum};

use crate::models::{LabelItem, LabelOutput, LabelsOutput};

#[derive(Debug, Args)]
pub struct LabelArgs {
    /// Session ID to label or unlabel
    pub id: String,

    /// Label names; new ones are created
    #[arg(required = true)]
    pub names: Vec<String>,
}

#[derive(Debug, Args)]
pub struct LabelsArgs {
    #[command(subcommand)]
    pub change: Option<LabelsChange>,
}

/// Changes to a Label itself, on every Session that has it.
#[derive(Debug, Subcommand)]
pub enum LabelsChange {
    /// Rename a label; renaming onto an existing label merges the two
    Rename { from: String, to: String },

    /// Give a label another colour
    Color {
        name: String,
        #[arg(value_enum)]
        color: ColorArg,
    },

    /// Delete a label; the sessions that had it stay
    Delete { name: String },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ColorArg {
    Orange,
    Blue,
    Green,
    Purple,
    Teal,
    Pink,
    Gray,
}

impl From<ColorArg> for LabelColor {
    fn from(value: ColorArg) -> Self {
        match value {
            ColorArg::Orange => LabelColor::Orange,
            ColorArg::Blue => LabelColor::Blue,
            ColorArg::Green => LabelColor::Green,
            ColorArg::Purple => LabelColor::Purple,
            ColorArg::Teal => LabelColor::Teal,
            ColorArg::Pink => LabelColor::Pink,
            ColorArg::Gray => LabelColor::Gray,
        }
    }
}

/// Gives a live or archived Session of any Harness the Labels, or takes
/// them away.
pub fn execute(history: &AgentHistory, args: &LabelArgs, labelled: bool) -> Result<LabelOutput> {
    let meta = super::find_session(history, &args.id)?;
    let labels = history.labels();
    for name in &args.names {
        let name = label_name(name).ok_or_else(|| anyhow!("A label needs a name"))?;
        labels.set(meta.harness, &meta.id, &name, labelled)?;
    }
    let book = labels.read();
    Ok(LabelOutput {
        action: if labelled {
            "Labelled"
        } else {
            "Labels removed"
        }
        .into(),
        title: meta.title().map(str::to_string),
        labels: book
            .of(meta.harness, &meta.id)
            .into_iter()
            .map(|label| label.name.clone())
            .collect(),
        id: meta.id,
        harness: meta.harness,
    })
}

/// Applies `change`, if any, then lists every Label.
pub fn labels(history: &AgentHistory, args: &LabelsArgs) -> Result<LabelsOutput> {
    let Some(change) = &args.change else {
        return Ok(list(history));
    };
    let labels = history.labels();
    let existing = |name: &str| -> Result<String> {
        let name = label_name(name).ok_or_else(|| anyhow!("A label needs a name"))?;
        if labels.read().label(&name).is_none() {
            return Err(anyhow!("No label named {name}"));
        }
        Ok(name)
    };
    let done = match change {
        LabelsChange::Rename { from, to } => {
            let from = existing(from)?;
            let merged =
                label_name(to).is_some_and(|to| to != from && labels.read().label(&to).is_some());
            let label = labels.rename(&from, to)?;
            if merged {
                format!("Merged {from} into {}", label.name)
            } else {
                format!("Renamed {from} to {}", label.name)
            }
        }
        LabelsChange::Color { name, color } => {
            let name = existing(name)?;
            let color = LabelColor::from(*color);
            labels.recolor(&name, color)?;
            format!("{name} is now {}", color.name())
        }
        LabelsChange::Delete { name } => {
            let name = existing(name)?;
            labels.delete(&name)?;
            format!("Deleted {name}")
        }
    };
    let mut output = list(history);
    output.change = Some(done);
    Ok(output)
}

/// Every Label with its colour and how many Sessions have it.
pub fn list(history: &AgentHistory) -> LabelsOutput {
    let book = history.labels().read();
    LabelsOutput {
        change: None,
        labels: book
            .labels()
            .iter()
            .map(|label| LabelItem {
                name: label.name.clone(),
                color: label.color.name().to_string(),
                sessions: book.count(&label.name),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use agent_history_lib::fixtures::build_fixture_home;

    use super::*;
    use crate::commands::list::{self, ListArgs, Selection, SortOrder};

    fn args(id: &str, names: &[&str]) -> LabelArgs {
        LabelArgs {
            id: id.to_string(),
            names: names.iter().map(|n| n.to_string()).collect(),
        }
    }

    #[test]
    fn labelled_sessions_list_by_label() {
        let home = tempfile::tempdir().unwrap();
        let roots = build_fixture_home(home.path(), 1_790_000_000_000).unwrap();
        let history = AgentHistory::with_roots(roots);
        let sessions = history.list_sessions(None);
        let (first, second) = (sessions[0].id.clone(), sessions[1].id.clone());
        let labelled = |history: &AgentHistory, labels: &[&str]| -> Vec<String> {
            let args = ListArgs {
                selection: Selection {
                    label: labels.iter().map(|l| l.to_string()).collect(),
                    ..Selection::default()
                },
                sort: SortOrder::Updated,
                by_project: false,
            };
            list::execute(history, None, &args)
                .unwrap()
                .conversations
                .into_iter()
                .map(|conv| conv.id)
                .collect()
        };

        let done = execute(&history, &args(&first, &["Bug", "ci"]), true).unwrap();
        assert_eq!(done.labels, ["bug", "ci"]);
        execute(&history, &args(&second, &["bug"]), true).unwrap();
        assert_eq!(labelled(&history, &["bug"]).len(), 2);
        assert_eq!(
            labelled(&history, &["bug", "ci"]),
            std::slice::from_ref(&first)
        );

        let all = list(&history);
        assert_eq!(all.labels[0].name, "bug");
        assert_eq!(all.labels[0].sessions, 2);

        execute(&history, &args(&first, &["ci"]), false).unwrap();
        assert!(labelled(&history, &["ci"]).is_empty());
        assert!(execute(&history, &args("no-such", &["x"]), true).is_err());
    }

    fn change(change: LabelsChange) -> LabelsArgs {
        LabelsArgs {
            change: Some(change),
        }
    }

    #[test]
    fn labels_are_renamed_merged_recoloured_and_deleted_everywhere() {
        let home = tempfile::tempdir().unwrap();
        let roots = build_fixture_home(home.path(), 1_790_000_000_000).unwrap();
        let history = AgentHistory::with_roots(roots);
        let sessions = history.list_sessions(None);
        let (first, second) = (sessions[0].id.clone(), sessions[1].id.clone());
        execute(&history, &args(&first, &["bug"]), true).unwrap();
        execute(&history, &args(&second, &["defect", "ci"]), true).unwrap();
        let names = |output: &LabelsOutput| -> Vec<String> {
            output.labels.iter().map(|l| l.name.clone()).collect()
        };

        let renamed = labels(
            &history,
            &change(LabelsChange::Rename {
                from: "bug".into(),
                to: "Regression".into(),
            }),
        )
        .unwrap();
        assert_eq!(renamed.change.as_deref(), Some("Renamed bug to regression"));
        assert!(names(&renamed).contains(&"regression".to_string()));

        let merged = labels(
            &history,
            &change(LabelsChange::Rename {
                from: "defect".into(),
                to: "regression".into(),
            }),
        )
        .unwrap();
        assert_eq!(
            merged.change.as_deref(),
            Some("Merged defect into regression")
        );
        let regression = merged
            .labels
            .iter()
            .find(|l| l.name == "regression")
            .unwrap();
        assert_eq!(regression.sessions, 2);

        let recoloured = labels(
            &history,
            &change(LabelsChange::Color {
                name: "ci".into(),
                color: ColorArg::Teal,
            }),
        )
        .unwrap();
        let ci = recoloured.labels.iter().find(|l| l.name == "ci").unwrap();
        assert_eq!(ci.color, "teal");

        let deleted = labels(
            &history,
            &change(LabelsChange::Delete { name: "ci".into() }),
        )
        .unwrap();
        assert_eq!(names(&deleted), ["regression"]);
        assert!(history.find_by_id(&second).is_some(), "the session stays");

        assert!(labels(
            &history,
            &change(LabelsChange::Delete {
                name: "nope".into()
            })
        )
        .is_err());
    }
}
