use agent_history_lib::{Harness, Settings};
use anyhow::Result;
use serde_json::{json, Map, Value};

use crate::rows::SortKey;

/// The TUI's view of the shared settings file. Only keys it changed are
/// written back, so the desktop app's keys survive.
#[derive(Debug, Clone, Default)]
struct ConfigFile {
    values: Map<String, Value>,
    changes: Vec<(String, Option<Value>)>,
}

#[derive(Debug, Clone, Copy)]
enum ConfigKey {
    Watcher,
    SortKey,
    SortDesc,
    FilterPath,
    ClaudeCommand,
    QuitAfterLaunch,
    GroupedMode,
    HarnessFilter,
}

impl ConfigFile {
    fn read() -> Self {
        Self::from_values(Settings::discover().read())
    }

    fn from_values(values: Map<String, Value>) -> Self {
        Self {
            values,
            changes: Vec::new(),
        }
    }

    #[cfg(test)]
    fn from_value(value: Value) -> Self {
        match value {
            Value::Object(values) => Self::from_values(values),
            _ => Self::default(),
        }
    }

    fn write(&self) -> Result<()> {
        Settings::discover().update(|values| {
            for (key, value) in &self.changes {
                match value {
                    Some(value) => values.insert(key.clone(), value.clone()),
                    None => values.remove(key),
                };
            }
        })?;
        Ok(())
    }

    fn bool(&self, key: ConfigKey, default: bool) -> bool {
        self.values
            .get(key.as_str())
            .and_then(Value::as_bool)
            .unwrap_or(default)
    }

    fn string(&self, key: ConfigKey, default: &str) -> String {
        self.optional_string(key)
            .unwrap_or_else(|| default.to_string())
    }

    fn optional_string(&self, key: ConfigKey) -> Option<String> {
        self.values
            .get(key.as_str())
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    fn set_bool(&mut self, key: ConfigKey, value: bool) {
        self.set(key, Some(json!(value)));
    }

    fn set_string(&mut self, key: ConfigKey, value: &str) {
        self.set(key, Some(json!(value)));
    }

    fn remove(&mut self, key: ConfigKey) {
        self.set(key, None);
    }

    fn set(&mut self, key: ConfigKey, value: Option<Value>) {
        let key = key.as_str().to_string();
        match &value {
            Some(value) => self.values.insert(key.clone(), value.clone()),
            None => self.values.remove(&key),
        };
        self.changes.push((key, value));
    }

    #[cfg(test)]
    fn get_raw(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }
}

impl ConfigKey {
    fn as_str(self) -> &'static str {
        match self {
            ConfigKey::Watcher => "watcher",
            ConfigKey::SortKey => "sort_key",
            ConfigKey::SortDesc => "sort_desc",
            ConfigKey::FilterPath => "filter_path",
            ConfigKey::ClaudeCommand => "claude_command",
            ConfigKey::QuitAfterLaunch => "quit_after_launch",
            ConfigKey::GroupedMode => "grouped_mode",
            ConfigKey::HarnessFilter => "harness_filter",
        }
    }
}

pub(crate) fn load_watcher_pref() -> bool {
    ConfigFile::read().bool(ConfigKey::Watcher, true)
}

pub(crate) fn save_watcher_pref(enabled: bool) -> Result<()> {
    let mut config = ConfigFile::read();
    config.set_bool(ConfigKey::Watcher, enabled);
    config.write()
}

pub(crate) fn load_sort_prefs() -> (SortKey, bool) {
    let config = ConfigFile::read();
    let sort_key = sort_key_from_config(&config.string(ConfigKey::SortKey, "created"));
    let sort_desc = config.bool(ConfigKey::SortDesc, true);

    (sort_key, sort_desc)
}

pub(crate) fn save_sort_prefs(key: SortKey, desc: bool) -> Result<()> {
    let mut config = ConfigFile::read();
    config.set_string(ConfigKey::SortKey, sort_key_to_config(key));
    config.set_bool(ConfigKey::SortDesc, desc);
    config.write()
}

pub(crate) fn load_filter_pref() -> Option<String> {
    ConfigFile::read().optional_string(ConfigKey::FilterPath)
}

pub(crate) fn save_filter_pref(path: Option<&str>) -> Result<()> {
    let mut config = ConfigFile::read();
    match path {
        Some(path) => config.set_string(ConfigKey::FilterPath, path),
        None => config.remove(ConfigKey::FilterPath),
    }

    config.write()
}

pub(crate) fn load_claude_command_pref() -> String {
    Settings::discover().harness_command(Harness::Claude)
}

pub(crate) fn save_claude_command_pref(command: &str) -> Result<()> {
    let mut config = ConfigFile::read();
    config.set_string(ConfigKey::ClaudeCommand, command);
    config.write()
}

pub(crate) fn load_quit_after_launch_pref() -> bool {
    ConfigFile::read().bool(ConfigKey::QuitAfterLaunch, true)
}

pub(crate) fn save_quit_after_launch_pref(quit_after_launch: bool) -> Result<()> {
    let mut config = ConfigFile::read();
    config.set_bool(ConfigKey::QuitAfterLaunch, quit_after_launch);
    config.write()
}

pub(crate) fn load_grouped_mode_pref() -> bool {
    ConfigFile::read().bool(ConfigKey::GroupedMode, true)
}

pub(crate) fn save_grouped_mode_pref(grouped: bool) -> Result<()> {
    let mut config = ConfigFile::read();
    config.set_bool(ConfigKey::GroupedMode, grouped);
    config.write()
}

pub(crate) fn load_harness_filter_pref() -> Option<Harness> {
    ConfigFile::read()
        .optional_string(ConfigKey::HarnessFilter)
        .and_then(|harness| harness_from_config(&harness))
}

pub(crate) fn save_harness_filter_pref(filter: Option<Harness>) -> Result<()> {
    let mut config = ConfigFile::read();
    match filter {
        Some(filter) => config.set_string(ConfigKey::HarnessFilter, harness_to_config(filter)),
        None => config.remove(ConfigKey::HarnessFilter),
    }

    config.write()
}

fn sort_key_from_config(key: &str) -> SortKey {
    match key {
        "path" => SortKey::Path,
        "last" => SortKey::LastMsg,
        _ => SortKey::Created,
    }
}

fn sort_key_to_config(key: SortKey) -> &'static str {
    match key {
        SortKey::Created => "created",
        SortKey::Path => "path",
        SortKey::LastMsg => "last",
    }
}

fn harness_from_config(harness: &str) -> Option<Harness> {
    match harness {
        "claude" => Some(Harness::Claude),
        "codex" => Some(Harness::Codex),
        "droid" => Some(Harness::Droid),
        "opencode" => Some(Harness::Opencode),
        "antigravity" => Some(Harness::Antigravity),
        _ => None,
    }
}

fn harness_to_config(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "claude",
        Harness::Codex => "codex",
        Harness::Droid => "droid",
        Harness::Opencode => "opencode",
        Harness::Antigravity => "antigravity",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_keys_use_stable_config_names() {
        assert_eq!(sort_key_to_config(SortKey::Created), "created");
        assert_eq!(sort_key_to_config(SortKey::Path), "path");
        assert_eq!(sort_key_to_config(SortKey::LastMsg), "last");
    }

    #[test]
    fn unknown_sort_key_defaults_to_created() {
        assert_eq!(sort_key_from_config("unexpected"), SortKey::Created);
    }

    #[test]
    fn harness_filters_use_stable_config_names() {
        assert_eq!(harness_to_config(Harness::Claude), "claude");
        assert_eq!(harness_to_config(Harness::Codex), "codex");
        assert_eq!(harness_to_config(Harness::Droid), "droid");
        assert_eq!(harness_to_config(Harness::Opencode), "opencode");
    }

    #[test]
    fn unknown_harness_filter_is_ignored() {
        assert_eq!(harness_from_config("unexpected"), None);
    }

    #[test]
    fn config_file_ignores_non_object_json() {
        let config = ConfigFile::from_value(json!(["not", "an", "object"]));

        assert!(config.bool(ConfigKey::Watcher, true));
        assert_eq!(config.string(ConfigKey::ClaudeCommand, "claude"), "claude");
    }

    #[test]
    fn config_file_ignores_wrong_typed_values() {
        let config = ConfigFile::from_value(json!({
            "watcher": "yes",
            "claude_command": false
        }));

        assert!(config.bool(ConfigKey::Watcher, true));
        assert_eq!(config.string(ConfigKey::ClaudeCommand, "claude"), "claude");
    }

    #[test]
    fn config_file_preserves_unknown_keys_when_setting_known_values() {
        let mut config = ConfigFile::from_value(json!({
            "future_option": {"keep": true}
        }));

        config.set_bool(ConfigKey::Watcher, false);

        assert!(!config.bool(ConfigKey::Watcher, true));
        assert_eq!(
            config.get_raw("future_option"),
            Some(&json!({"keep": true}))
        );
    }

    #[test]
    fn config_file_removes_optional_key_without_touching_unknown_values() {
        let mut config = ConfigFile::from_value(json!({
            "filter_path": "/tmp/project",
            "future_option": "keep"
        }));

        config.remove(ConfigKey::FilterPath);

        assert_eq!(config.optional_string(ConfigKey::FilterPath), None);
        assert_eq!(config.get_raw("future_option"), Some(&json!("keep")));
    }
}
