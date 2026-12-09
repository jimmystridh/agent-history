//! Settings shared by every agent-history frontend, in
//! `$XDG_CONFIG_HOME/agent-history/config.json`.
//!
//! The file is one JSON object. Harness commands and the terminal live at the
//! top level and are shared; each frontend may keep its own view state, the
//! desktop app under `"desktop"`. Writers re-read the file under a lock and
//! change only their own keys, so frontends running at the same time never
//! undo each other's changes.

use fs2::FileExt;
use serde_json::{Map, Value};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::harness::Harness;
use crate::paths::config_dir;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    file: PathBuf,
}

impl Settings {
    pub fn discover() -> Self {
        Self::at(config_dir().join("config.json"))
    }

    pub fn at(file: PathBuf) -> Self {
        Self { file }
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    pub fn read(&self) -> Map<String, Value> {
        fs::read_to_string(&self.file)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|value| match value {
                Value::Object(values) => Some(values),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// Re-reads the file, applies `change`, and atomically replaces it.
    pub fn update(&self, change: impl FnOnce(&mut Map<String, Value>)) -> Result<()> {
        let dir = self.file.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(dir)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("config.json.lock"))?;
        lock.lock_exclusive()?;
        let mut values = self.read();
        change(&mut values);
        let staged = self.file.with_extension("json.tmp");
        fs::write(
            &staged,
            serde_json::to_string_pretty(&Value::Object(values))?,
        )?;
        fs::rename(&staged, &self.file)?;
        Ok(())
    }

    /// The command that starts a Harness, e.g. `claude` or `env X=1 claude-work`.
    pub fn harness_command(&self, harness: Harness) -> String {
        self.read()
            .get(command_key(harness))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|command| !command.is_empty())
            .map(String::from)
            .unwrap_or_else(|| default_command(harness).into())
    }

    pub fn set_harness_command(&self, harness: Harness, command: &str) -> Result<()> {
        self.update(|values| {
            values.insert(command_key(harness).into(), Value::String(command.into()));
        })
    }

    /// The terminal app chosen for resuming Sessions, if any.
    pub fn terminal(&self) -> Option<String> {
        self.read()
            .get("terminal")
            .and_then(Value::as_str)
            .map(String::from)
    }

    pub fn set_terminal(&self, terminal: Option<&str>) -> Result<()> {
        self.update(|values| match terminal {
            Some(terminal) => {
                values.insert("terminal".into(), Value::String(terminal.into()));
            }
            None => {
                values.remove("terminal");
            }
        })
    }

    /// One frontend's own settings object, e.g. `section("desktop")`.
    pub fn section(&self, name: &str) -> Map<String, Value> {
        match self.read().remove(name) {
            Some(Value::Object(values)) => values,
            _ => Map::new(),
        }
    }

    pub fn update_section(
        &self,
        name: &str,
        change: impl FnOnce(&mut Map<String, Value>),
    ) -> Result<()> {
        self.update(|values| {
            let mut section = match values.remove(name) {
                Some(Value::Object(section)) => section,
                _ => Map::new(),
            };
            change(&mut section);
            values.insert(name.into(), Value::Object(section));
        })
    }
}

fn command_key(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "claude_command",
        Harness::Codex => "codex_command",
        Harness::Droid => "droid_command",
        Harness::Opencode => "opencode_command",
        Harness::Antigravity => "antigravity_command",
    }
}

fn default_command(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "claude",
        Harness::Codex => "codex",
        Harness::Droid => "droid",
        Harness::Opencode => "opencode",
        Harness::Antigravity => "agy",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    #[test]
    fn update_keeps_keys_written_by_other_frontends() {
        let temp = TempDir::new().expect("tempdir");
        let settings = Settings::at(temp.path().join("config.json"));
        fs::write(
            settings.file(),
            r#"{"sort_key":"updated","claude_command":"claude-work"}"#,
        )
        .expect("seed");

        settings
            .update_section("desktop", |desktop| {
                desktop.insert("sidebar".into(), json!("by_date"));
            })
            .expect("update");

        let values = settings.read();
        assert_eq!(values["sort_key"], json!("updated"), "TUI key untouched");
        assert_eq!(settings.section("desktop")["sidebar"], json!("by_date"));
        assert_eq!(settings.harness_command(Harness::Claude), "claude-work");
        assert_eq!(settings.harness_command(Harness::Codex), "codex");
    }

    #[test]
    fn unreadable_file_reads_as_empty() {
        let temp = TempDir::new().expect("tempdir");
        let settings = Settings::at(temp.path().join("config.json"));
        fs::write(settings.file(), "[1,2]").expect("seed");
        assert!(settings.read().is_empty());
        settings.set_terminal(Some("ghostty")).expect("write");
        assert_eq!(settings.terminal().as_deref(), Some("ghostty"));
    }
}
