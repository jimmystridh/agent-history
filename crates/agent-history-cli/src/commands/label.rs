use agent_history_lib::{label_name, AgentHistory};
use anyhow::{anyhow, Result};
use clap::Args;

use crate::models::{LabelItem, LabelOutput, LabelsOutput};

#[derive(Debug, Args)]
pub struct LabelArgs {
    /// Session ID to label or unlabel
    pub id: String,

    /// Label names; new ones are created
    #[arg(required = true)]
    pub names: Vec<String>,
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

/// Every Label with its colour and how many Sessions have it.
pub fn list(history: &AgentHistory) -> LabelsOutput {
    let book = history.labels().read();
    LabelsOutput {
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
    use crate::commands::list::{self, ListArgs};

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
                archived: false,
                starred: false,
                label: labels.iter().map(|l| l.to_string()).collect(),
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
}
