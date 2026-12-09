use agent_history_lib::fixtures::build_fixture_home;
use agent_history_lib::{export_html, sort_conversations_by_earliest, ChatReader, HistoryRoots};
use anyhow::Result;
use std::path::PathBuf;
use tempfile::TempDir;

use crate::shell_integration::print_shell_init;

pub(crate) struct StartupContext {
    pub(crate) demo_temp_dir: Option<TempDir>,
    pub(crate) roots: HistoryRoots,
}

pub(crate) fn prepare_startup(args: &[String]) -> Result<Option<StartupContext>> {
    let startup_args = StartupArgs::parse(args);

    if startup_args.init_requested {
        if let Some(shell) = startup_args.init_shell.as_deref() {
            print_shell_init(shell);
            return Ok(None);
        }

        eprintln!("Usage: agent-history init <shell>");
        eprintln!("Supported shells: zsh, bash, fish");
        std::process::exit(1);
    }

    let (demo_temp_dir, base_roots) = if startup_args.demo {
        let temp_dir = tempfile::Builder::new()
            .prefix("agent-history-demo-")
            .tempdir()?;
        let roots = build_fixture_home(temp_dir.path(), chrono::Utc::now().timestamp_millis())?;
        (Some(temp_dir), roots)
    } else {
        (None, HistoryRoots::discover())
    };

    let claude_projects = startup_args
        .projects_override(None)
        .unwrap_or_else(|| base_roots.claude_projects.clone());
    let roots = HistoryRoots {
        claude_projects,
        ..base_roots
    };
    let reader = ChatReader::with_projects_dir(roots.claude_projects.clone());

    if let Some(command) = startup_args.command {
        match command {
            StartupCommand::OldestPath => print_oldest_path(&reader)?,
            StartupCommand::Oldest => print_oldest_conversation(&reader)?,
            StartupCommand::ExportOldest => export_oldest_conversation(&reader)?,
            StartupCommand::ExportId(id) => export_conversation_by_id(&reader, &id)?,
        }
        return Ok(None);
    }

    Ok(Some(StartupContext {
        demo_temp_dir,
        roots,
    }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StartupArgs {
    init_requested: bool,
    init_shell: Option<String>,
    demo: bool,
    projects_dir: Option<PathBuf>,
    command: Option<StartupCommand>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StartupCommand {
    OldestPath,
    Oldest,
    ExportOldest,
    ExportId(String),
}

impl StartupArgs {
    fn parse(args: &[String]) -> Self {
        let init_index = args.iter().position(|arg| arg == "init");
        let projects_dir = parse_projects_dir(args);

        Self {
            init_requested: init_index.is_some(),
            init_shell: init_index.and_then(|idx| args.get(idx + 1).cloned()),
            demo: args.iter().any(|arg| arg == "--demo"),
            projects_dir,
            command: parse_startup_command(args),
        }
    }

    fn projects_override(&self, default_override: Option<PathBuf>) -> Option<PathBuf> {
        self.projects_dir.clone().or(default_override)
    }
}

fn parse_projects_dir(args: &[String]) -> Option<PathBuf> {
    let mut projects_dir = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--projects-dir" && i + 1 < args.len() {
            projects_dir = Some(PathBuf::from(args[i + 1].clone()));
            i += 1;
        }
        i += 1;
    }
    projects_dir
}

fn parse_startup_command(args: &[String]) -> Option<StartupCommand> {
    if args.iter().any(|arg| arg == "--oldest-path") {
        return Some(StartupCommand::OldestPath);
    }

    if args.iter().any(|arg| arg == "--oldest") {
        return Some(StartupCommand::Oldest);
    }

    if args.iter().any(|arg| arg == "--export-oldest") {
        return Some(StartupCommand::ExportOldest);
    }

    args.iter()
        .position(|arg| arg == "--export-id")
        .and_then(|idx| args.get(idx + 1))
        .cloned()
        .map(StartupCommand::ExportId)
}

fn print_oldest_path(reader: &ChatReader) -> Result<()> {
    let mut list = reader.list_conversations()?;
    if list.is_empty() {
        println!("No conversations found.");
        return Ok(());
    }

    sort_conversations_by_earliest(&mut list);
    let pick = &list[0];
    println!("{}", pick.file.display());
    Ok(())
}

fn print_oldest_conversation(reader: &ChatReader) -> Result<()> {
    let mut list = reader.list_conversations()?;
    if list.is_empty() {
        println!("No conversations found.");
        return Ok(());
    }

    sort_conversations_by_earliest(&mut list);
    let pick = &list[0];
    let (_, transcript) = reader.get_transcript_by_id(&pick.id)?;
    let (_, lines) = crate::message_format::render_message_lines(&transcript, true, true);
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

fn export_oldest_conversation(reader: &ChatReader) -> Result<()> {
    let mut list = reader.list_conversations()?;
    if list.is_empty() {
        println!("No conversations found.");
        return Ok(());
    }

    sort_conversations_by_earliest(&mut list);
    let pick = &list[0];
    let (meta, transcript) = reader.get_transcript_by_id(&pick.id)?;
    let path = export_html(
        &std::env::current_dir()?.join("exports"),
        &pick.id,
        &meta.path.unwrap_or_default(),
        &transcript,
    )?;
    println!("Exported: {}", path.display());
    Ok(())
}

fn export_conversation_by_id(reader: &ChatReader, id: &str) -> Result<()> {
    let (meta, transcript) = reader.get_transcript_by_id(id)?;
    let path = export_html(
        &std::env::current_dir()?.join("exports"),
        id,
        &meta.path.unwrap_or_default(),
        &transcript,
    )?;
    println!("Exported: {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn parser_captures_init_shell() {
        let parsed = StartupArgs::parse(&args(&["agent-history", "init", "zsh"]));

        assert!(parsed.init_requested);
        assert_eq!(parsed.init_shell.as_deref(), Some("zsh"));
    }

    #[test]
    fn parser_keeps_init_request_when_shell_is_missing() {
        let parsed = StartupArgs::parse(&args(&["agent-history", "init"]));

        assert!(parsed.init_requested);
        assert_eq!(parsed.init_shell, None);
    }

    #[test]
    fn parser_uses_last_projects_dir_flag() {
        let parsed = StartupArgs::parse(&args(&[
            "agent-history",
            "--projects-dir",
            "/tmp/one",
            "--projects-dir",
            "/tmp/two",
        ]));

        assert_eq!(parsed.projects_dir, Some(PathBuf::from("/tmp/two")));
    }

    #[test]
    fn explicit_projects_dir_overrides_demo_default() {
        let parsed = StartupArgs::parse(&args(&[
            "agent-history",
            "--demo",
            "--projects-dir",
            "/tmp/real",
        ]));

        assert!(parsed.demo);
        assert_eq!(
            parsed.projects_override(Some(PathBuf::from("/tmp/demo"))),
            Some(PathBuf::from("/tmp/real"))
        );
    }

    #[test]
    fn parser_preserves_startup_command_precedence() {
        let parsed = StartupArgs::parse(&args(&[
            "agent-history",
            "--export-id",
            "abc",
            "--oldest",
            "--oldest-path",
        ]));

        assert_eq!(parsed.command, Some(StartupCommand::OldestPath));
    }

    #[test]
    fn parser_ignores_export_id_without_value() {
        let parsed = StartupArgs::parse(&args(&["agent-history", "--export-id"]));

        assert_eq!(parsed.command, None);
    }
}
