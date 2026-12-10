use agent_history_lib::AgentHistory;
use anyhow::Result;
use clap::Args;

use crate::models::StarOutput;

#[derive(Debug, Args)]
pub struct StarArgs {
    /// Session ID to star or unstar
    pub id: String,
}

/// Stars or unstars a live or archived Session of any Harness.
pub fn execute(history: &AgentHistory, args: &StarArgs, starred: bool) -> Result<StarOutput> {
    let meta = super::find_session(history, &args.id)?;
    history.stars().set(meta.harness, &meta.id, starred)?;
    Ok(StarOutput {
        action: if starred { "Starred" } else { "Star removed" }.into(),
        title: meta.title().map(str::to_string),
        id: meta.id,
        harness: meta.harness,
    })
}

#[cfg(test)]
mod tests {
    use agent_history_lib::fixtures::build_fixture_home;

    use super::*;
    use crate::commands::list::{self, ListArgs, Selection, SortOrder};

    #[test]
    fn starred_sessions_list_on_their_own() {
        let home = tempfile::tempdir().unwrap();
        let roots = build_fixture_home(home.path(), 1_790_000_000_000).unwrap();
        let history = AgentHistory::with_roots(roots);
        let id = history.list_sessions(None)[0].id.clone();
        let starred = |history: &AgentHistory| -> Vec<String> {
            let args = ListArgs {
                selection: Selection {
                    starred: true,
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

        let done = execute(&history, &StarArgs { id: id.clone() }, true).unwrap();
        assert_eq!(done.action, "Starred");
        assert_eq!(starred(&history), std::slice::from_ref(&id));

        execute(&history, &StarArgs { id: id.clone() }, false).unwrap();
        assert!(starred(&history).is_empty());
        assert!(
            execute(
                &history,
                &StarArgs {
                    id: "no-such".into()
                },
                true
            )
            .is_err(),
            "unknown sessions are refused"
        );
    }
}
