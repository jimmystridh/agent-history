//! Native activity signals for sidebar status. Mutation safeguards are independent.
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde::{Deserialize, Serialize};
use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};

use crate::{AgentHistory, Harness};

/// Ownership can outlast a turn. An idle writer still prevents a second resume.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub enum Activity {
    Open,
    Idle,
    Working,
    Waiting,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveSession {
    pub harness: Harness,
    pub id: String,
    pub activity: Activity,
    pub background: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeSession {
    session_id: String,
    pid: u32,
    kind: Option<String>,
    status: Option<String>,
    started_at: Option<u64>,
    proc_start: Option<serde_json::Value>,
}

impl ClaudeSession {
    fn owner_alive(&self) -> bool {
        if self.pid == 0 || self.pid > i32::MAX as u32 {
            return false;
        }
        let pid = Pid::from_u32(self.pid);
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing(),
        );
        let Some(process) = system.process(pid) else {
            return false;
        };
        if matches!(
            process.status(),
            ProcessStatus::Zombie | ProcessStatus::Dead
        ) {
            return false;
        }
        // A dead terminal can leave a record behind and its PID can be reused.
        let start = process.start_time();
        if let Some(recorded) = self
            .proc_start
            .as_ref()
            .and_then(|value| value.as_str())
            .and_then(|value| chrono::NaiveDateTime::parse_from_str(value, "%a %b %e %T %Y").ok())
        {
            return recorded.and_utc().timestamp().abs_diff(start as i64) <= 1
                || recorded
                    .and_local_timezone(chrono::Local)
                    .earliest()
                    .iter()
                    .any(|time| time.timestamp().abs_diff(start as i64) <= 1);
        }
        self.started_at.is_none_or(|ms| start <= ms / 1000 + 1)
    }
}

fn claude_records(projects: &Path) -> impl Iterator<Item = ClaudeSession> {
    projects
        .parent()
        .and_then(|dir| fs::read_dir(dir.join("sessions")).ok())
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path.extension()? != "json" {
                return None;
            }
            let pid = path.file_stem()?.to_str()?.parse::<u32>().ok()?;
            let record: ClaudeSession = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
            (record.pid == pid).then_some(record)
        })
}

#[cfg(test)]
fn claude_open(projects: &Path, id: &str) -> bool {
    claude_records(projects).any(|record| record.session_id == id && record.owner_alive())
}

fn held_locks(dir: &Path) -> impl Iterator<Item = String> {
    fs::read_dir(dir).into_iter().flatten().filter_map(|entry| {
        let path = entry.ok()?.path();
        if path.extension()? != "lock" || !path.is_file() {
            return None;
        }
        let file = File::open(&path).ok()?;
        matches!(file.try_lock_shared(), Err(fs::TryLockError::WouldBlock))
            .then(|| path.file_stem()?.to_str().map(String::from))?
    })
}

fn codex_activity(path: &Path) -> Option<Activity> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    const WINDOW: u64 = 128 * 1024;
    file.seek(SeekFrom::Start(len.saturating_sub(WINDOW)))
        .ok()?;
    let mut bytes = Vec::new();
    file.take(WINDOW).read_to_end(&mut bytes).ok()?;
    for line in bytes.rsplit(|c| *c == b'\n') {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        let event = value["payload"]["type"].as_str();
        // A long tool result may push task_started outside the bounded read.
        if value["type"] == "response_item"
            && event == Some("function_call")
            && matches!(
                value["payload"]["name"].as_str(),
                Some("request_user_input" | "request_user_input_async")
            )
        {
            return Some(Activity::Waiting);
        }
        if value["type"] == "response_item"
            && matches!(
                event,
                Some(
                    "reasoning"
                        | "function_call"
                        | "function_call_output"
                        | "custom_tool_call"
                        | "custom_tool_call_output"
                        | "web_search_call"
                        | "image_generation_call"
                )
            )
        {
            return Some(Activity::Working);
        }
        if value["type"] != "event_msg" {
            continue;
        }
        match event {
            Some("request_user_input" | "approval_requested") => return Some(Activity::Waiting),
            Some("task_complete" | "turn_aborted" | "turn_complete") => {
                return Some(Activity::Idle)
            }
            Some(
                "task_started" | "turn_started" | "user_message" | "exec_command_begin"
                | "agent_message" | "item_started" | "exec_command_end",
            ) => return Some(Activity::Working),
            _ => {}
        }
    }
    None
}

impl AgentHistory {
    /// Sample ownership in one pass without opening every historical transcript.
    /// This is for display. Mutations still check the full Session family.
    pub fn live_sessions(&self) -> Vec<LiveSession> {
        let mut live = Vec::new();
        for record in claude_records(self.claude_projects_dir()).filter(ClaudeSession::owner_alive)
        {
            live.push(LiveSession {
                harness: Harness::Claude,
                id: record.session_id,
                activity: match record.status.as_deref() {
                    Some("idle" | "shell") => Activity::Idle,
                    Some("busy" | "working") => Activity::Working,
                    Some("waiting") => Activity::Waiting,
                    _ => Activity::Open,
                },
                background: record.kind.as_deref() == Some("background"),
            });
        }
        let home = self.codex_reader().home();
        let locks = held_locks(&home.root().join("thread-writer-locks")).collect::<Vec<_>>();
        let db = (!locks.is_empty())
            .then(|| crate::codex_store::open_state_db(home, false).ok())
            .flatten();
        for id in locks {
            let activity = db
                .as_ref()
                .and_then(|conn| {
                    conn.query_row(
                        "SELECT rollout_path FROM threads WHERE id=?1",
                        [&id],
                        |row| row.get::<_, String>(0),
                    )
                    .ok()
                })
                .and_then(|path| codex_activity(Path::new(&path)))
                .unwrap_or(Activity::Open);
            live.push(LiveSession {
                harness: Harness::Codex,
                id,
                activity,
                background: false,
            });
        }
        for id in self.antigravity_reader().running_ids() {
            live.push(LiveSession {
                harness: Harness::Antigravity,
                id,
                activity: Activity::Working,
                background: false,
            });
        }
        live
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_matching_live_claude_process_owns_the_session() {
        let tmp = tempfile::tempdir().unwrap();
        let projects = tmp.path().join("projects");
        let records = tmp.path().join("sessions");
        fs::create_dir(&records).unwrap();
        let pid = std::process::id();
        let path = records.join(format!("{pid}.json"));
        let mut record = json!({"pid":pid,"sessionId":"abc","status":"idle","startedAt":chrono::Utc::now().timestamp_millis()});
        fs::write(&path, record.to_string()).unwrap();
        assert!(claude_open(&projects, "abc"));
        let roots = crate::HistoryRoots::under_home(tmp.path());
        let history = AgentHistory::with_roots(crate::HistoryRoots {
            claude_projects: projects.clone(),
            ..roots
        });
        assert_eq!(history.live_sessions()[0].activity, Activity::Idle);
        record["status"] = json!("busy");
        record["kind"] = json!("background");
        fs::write(&path, record.to_string()).unwrap();
        let owner = history.live_sessions().remove(0);
        assert!(owner.background);
        assert_eq!(owner.activity, Activity::Working);
        record["status"] = json!("waiting");
        fs::write(&path, record.to_string()).unwrap();
        assert_eq!(history.live_sessions()[0].activity, Activity::Waiting);
        assert!(!claude_open(&projects, "another"));
        record["startedAt"] = json!(1);
        fs::write(&path, record.to_string()).unwrap();
        assert!(!claude_open(&projects, "abc"));
        fs::write(&path, "{").unwrap();
        assert!(!claude_open(&projects, "abc"));
    }

    #[test]
    fn only_a_held_writer_lock_makes_a_codex_session_live() {
        let home = tempfile::tempdir().unwrap();
        let roots = crate::fixtures::build_fixture_home(home.path(), 1_800_000_000_000).unwrap();
        let history = AgentHistory::with_roots(roots);
        let meta = history.list_sessions(Some(Harness::Codex)).remove(0);
        let path = history.codex_reader().home().writer_lock(&meta.id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lock = File::create(path).unwrap();
        let activity = || {
            history
                .live_sessions()
                .into_iter()
                .find(|live| live.id == meta.id)
                .map(|live| live.activity)
        };
        assert_eq!(activity(), None);
        lock.lock().unwrap();
        fs::write(&meta.file, r#"{"type":"response_item","payload":{"type":"function_call","name":"request_user_input"}}"#).unwrap();
        assert_eq!(activity(), Some(Activity::Waiting));
        fs::write(
            &meta.file,
            r#"{"type":"event_msg","payload":{"type":"task_complete"}}"#,
        )
        .unwrap();
        assert_eq!(activity(), Some(Activity::Idle));
        drop(lock);
        assert_eq!(activity(), None);
    }

    #[test]
    fn codex_uses_the_last_turn_boundary_even_with_an_incomplete_record() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("rollout.jsonl");
        let event = |kind| json!({"type":"event_msg","payload":{"type":kind}});
        fs::write(
            &path,
            format!("{}\n{}\n{{", event("task_complete"), event("task_started")),
        )
        .unwrap();
        assert_eq!(codex_activity(&path), Some(Activity::Working));
        fs::write(
            &path,
            format!("{}\n{}\n", event("task_started"), event("turn_aborted")),
        )
        .unwrap();
        assert_eq!(codex_activity(&path), Some(Activity::Idle));
    }

    #[test]
    fn long_codex_turns_remain_working_between_tools_until_completion() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("rollout.jsonl");
        for kind in ["custom_tool_call", "function_call_output", "reasoning"] {
            let item = json!({"type":"response_item","payload":{"type":kind}});
            let tail = format!("{}\n{item}\n", "x".repeat(150_000));
            fs::write(&path, &tail).unwrap();
            assert_eq!(codex_activity(&path), Some(Activity::Working));
            let complete = json!({"type":"event_msg","payload":{"type":"task_complete"}});
            fs::write(&path, format!("{tail}{complete}\n")).unwrap();
            assert_eq!(codex_activity(&path), Some(Activity::Idle));
        }
    }
}
