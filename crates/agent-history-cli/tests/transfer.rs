use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{json, Value};
use tempfile::tempdir;

const ID: &str = "03125e23-a63d-44f7-86f1-8c7c75cc48c4";

fn rollout(dir: &Path) -> std::path::PathBuf {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join(format!("rollout-2026-03-04T05-06-07-{ID}.jsonl"));
    let ts = "2026-03-04T05:06:07Z";
    let header = json!({"timestamp":ts,"type":"session_meta","payload":{"id":ID,"timestamp":ts,"cwd":dir,
        "originator":"codex_cli_rs","cli_version":"0.141.0","source":"cli","model_provider":"openai"}});
    let message = json!({"timestamp":ts,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"archive fixture"}]}});
    let event = json!({"timestamp":ts,"type":"event_msg","payload":{"type":"user_message","message":"archive fixture"}});
    fs::write(&path, format!("{header}\n{message}\n{event}\n")).unwrap();
    path
}

fn ah(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ah"))
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("CODEX_HOME", home.join("codex"))
        .env("CLAUDE_CONFIG_DIR", home.join("claude"))
        .args(["-f", "json"])
        .args(args)
        .output()
        .unwrap()
}

fn run(home: &Path, args: &[&str]) -> Value {
    let output = ah(home, args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn transfer_from_archive_uses_configured_homes_and_leaves_the_original() {
    let temp = tempdir().unwrap();
    let home = temp.path();
    let path = rollout(&home.join("codex/archived_sessions"));
    let original = fs::read(&path).unwrap();
    let live_only = ah(home, &["-H", "codex", "transfer", ID, "--to", "claude"]);
    assert!(!live_only.status.success());
    assert!(String::from_utf8_lossy(&live_only.stderr).contains("--archived"));
    let copy = run(
        home,
        &["-H", "codex", "convert", ID, "--to", "claude", "--archived"],
    );
    assert_ne!(copy["new_id"], ID);
    assert_eq!(copy["message_count"], 1);
    let claude = Path::new(copy["new_path"].as_str().unwrap());
    assert!(claude.starts_with(home.join("claude/projects")));
    let returned = run(
        home,
        &[
            "-H",
            "claude",
            "transfer",
            copy["new_id"].as_str().unwrap(),
            "--to",
            "codex",
        ],
    );
    let codex = Path::new(returned["new_path"].as_str().unwrap());
    assert!(codex.starts_with(home.join("codex/sessions")));
    let rows = fs::read_to_string(codex).unwrap();
    let payloads: Vec<_> = rows
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|v| v["type"] == "response_item")
        .collect();
    assert_eq!(payloads.len(), 1);
    assert_eq!(
        payloads[0]["payload"]["content"][0]["text"],
        "archive fixture"
    );
    assert_eq!(fs::read(path).unwrap(), original);
}
