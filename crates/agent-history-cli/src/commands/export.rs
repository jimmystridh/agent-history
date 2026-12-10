use std::path::PathBuf;
use std::process::Command;

use agent_history_lib::{export_html, AgentHistory};
use anyhow::{bail, Context, Result};
use clap::Args;

use crate::models::ExportOutput;

#[derive(Debug, Args)]
pub struct ExportArgs {
    /// Session ID to export
    pub id: String,

    /// Directory to write the HTML file to [default: the desktop app's
    /// exports folder, ~/.local/share/agent-history/exports]
    #[arg(short, long, value_name = "DIR")]
    pub out: Option<PathBuf>,

    /// Open the file once written
    #[arg(long)]
    pub open: bool,
}

/// Writes a live or archived Session of any Harness as one standalone HTML
/// file, the same page the desktop app's "Export as HTML" makes.
pub fn execute(history: &AgentHistory, args: &ExportArgs) -> Result<ExportOutput> {
    let meta = super::find_session(history, &args.id)?;
    let transcript = history
        .get_transcript_for(&meta.locator())
        .with_context(|| format!("couldn't read session {}", meta.id))?;
    let title = super::session_title(history, &meta);
    let dir = args
        .out
        .clone()
        .unwrap_or_else(|| history.data_dir().join("exports"));
    let file = export_html(
        &dir,
        &title,
        meta.path.as_deref().unwrap_or_default(),
        &transcript,
    )?;
    if args.open {
        open(&file)?;
    }
    Ok(ExportOutput {
        id: meta.id,
        harness: meta.harness,
        title,
        file: file.display().to_string(),
        opened: args.open,
    })
}

fn open(file: &std::path::Path) -> Result<()> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let status = Command::new(opener)
        .arg(file)
        .status()
        .with_context(|| format!("couldn't run {opener}"))?;
    if !status.success() {
        bail!("{opener} couldn't open {}", file.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use agent_history_lib::fixtures::build_fixture_home;
    use agent_history_lib::Harness;

    use super::*;

    #[test]
    fn exports_land_in_the_chosen_folder_as_html() {
        let home = tempfile::tempdir().unwrap();
        let roots = build_fixture_home(home.path(), 1_790_000_000_000).unwrap();
        let history = AgentHistory::with_roots(roots);
        let out = home.path().join("exports");
        for harness in [Harness::Claude, Harness::Codex] {
            let meta = history.list_sessions(Some(harness))[0].clone();
            let args = ExportArgs {
                id: meta.id.clone(),
                out: Some(out.clone()),
                open: false,
            };

            let exported = execute(&history, &args).unwrap();

            assert!(exported.file.starts_with(out.to_str().unwrap()));
            let html = std::fs::read_to_string(&exported.file).unwrap();
            assert!(html.starts_with("<!doctype html>"), "{harness:?}");
            assert!(exported.file.ends_with(".html"));
            assert!(!exported.title.is_empty());
        }
    }
}
