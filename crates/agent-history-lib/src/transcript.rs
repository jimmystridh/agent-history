//! Harness-independent Transcript model: Turns made of typed Parts.

use serde::Serialize;
use serde_json::Value;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Transcript {
    pub turns: Vec<Turn>,
    pub usage: Option<TokenUsage>,
    /// Per-response usage retained for model-specific cost estimates.
    pub usage_records: Vec<UsageRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Turn {
    /// Stable identity derived from the Harness's own ids.
    pub key: String,
    pub role: Role,
    pub model: Option<String>,
    pub timestamp_ms: Option<i64>,
    pub parts: Vec<Part>,
    /// Usage charged for this assistant response group.
    pub usage_records: Vec<UsageRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(
    clippy::large_enum_variant,
    reason = "Tool calls are most of an agent Transcript's Parts; boxing them would add an allocation to most Parts"
)]
pub enum Part {
    Text { key: String, text: String },
    Thinking { key: String, text: String },
    ToolCall(ToolCall),
    Notice { key: String, text: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Read,
    Search,
    Command,
    Edit,
    SubAgent,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolCall {
    pub key: String,
    /// The Harness's own tool label, e.g. `Bash`, `exec_command`, `grep`.
    pub name: String,
    pub kind: ToolKind,
    /// The one-line target shown next to the verb: a path, command or query.
    pub target: String,
    pub input: Value,
    pub edits: Vec<FileEdit>,
    pub output: Option<String>,
    pub status: ToolStatus,
    pub duration_ms: Option<i64>,
    pub child: Option<ChildRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileEdit {
    pub path: String,
    pub change: EditChange,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EditChange {
    Replace { old: String, new: String },
    Write { content: String },
    Diff { unified: String },
    Delete,
}

/// A link from a sub-agent Tool call to the Child Session it started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChildRef {
    pub id: String,
    pub file: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
    pub cached: u64,
    pub cache_write: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct UsageRecord {
    pub model: Option<String>,
    pub usage: TokenUsage,
    /// Prompt size for pricing tiers that charge differently for long context.
    pub context_tokens: Option<u64>,
}

impl Part {
    pub fn key(&self) -> &str {
        match self {
            Self::Text { key, .. } | Self::Thinking { key, .. } | Self::Notice { key, .. } => key,
            Self::ToolCall(call) => &call.key,
        }
    }

    pub fn as_tool_call(&self) -> Option<&ToolCall> {
        match self {
            Self::ToolCall(call) => Some(call),
            _ => None,
        }
    }
}

impl ToolCall {
    pub fn new(key: impl Into<String>, name: impl Into<String>, input: Value) -> Self {
        let name = name.into();
        let kind = classify_tool(&name, &input);
        let target = tool_target(&input);
        let edits = edits_from_input(&name, &input);
        Self {
            key: key.into(),
            name,
            kind,
            target,
            input,
            edits,
            output: None,
            status: ToolStatus::Running,
            duration_ms: None,
            child: None,
        }
    }

    pub fn with_kind(mut self, kind: ToolKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn with_target(mut self, target: impl Into<String>) -> Self {
        self.target = target.into();
        self
    }

    pub fn finish(&mut self, output: Option<String>, failed: bool) {
        self.output = output.filter(|text| !text.trim().is_empty());
        self.status = if failed {
            ToolStatus::Failed
        } else {
            ToolStatus::Succeeded
        };
    }

    /// Lines added and removed across this call's edits.
    pub fn diff_stats(&self) -> (usize, usize) {
        self.edits.iter().fold((0, 0), |(added, removed), edit| {
            let (a, r) = edit.change.line_stats();
            (added + a, removed + r)
        })
    }
}

impl EditChange {
    pub fn line_stats(&self) -> (usize, usize) {
        match self {
            Self::Replace { old, new } => {
                let diff = similar::TextDiff::from_lines(old, new);
                diff.iter_all_changes()
                    .fold((0, 0), |(a, r), change| match change.tag() {
                        similar::ChangeTag::Insert => (a + 1, r),
                        similar::ChangeTag::Delete => (a, r + 1),
                        similar::ChangeTag::Equal => (a, r),
                    })
            }
            Self::Write { content } => (content.lines().count(), 0),
            Self::Diff { unified } => unified
                .lines()
                .filter(|line| !line.starts_with("+++") && !line.starts_with("---"))
                .fold((0, 0), |(a, r), line| {
                    if line.starts_with('+') {
                        (a + 1, r)
                    } else if line.starts_with('-') {
                        (a, r + 1)
                    } else {
                        (a, r)
                    }
                }),
            Self::Delete => (0, 0),
        }
    }
}

impl TokenUsage {
    pub fn add(&mut self, other: TokenUsage) {
        self.input += other.input;
        self.output += other.output;
        self.cached += other.cached;
        self.cache_write += other.cache_write;
    }

    pub fn is_empty(&self) -> bool {
        self.input == 0 && self.output == 0 && self.cached == 0 && self.cache_write == 0
    }
}

impl Transcript {
    pub fn tool_calls(&self) -> impl Iterator<Item = &ToolCall> {
        self.turns
            .iter()
            .flat_map(|turn| turn.parts.iter())
            .filter_map(Part::as_tool_call)
    }

    pub fn tool_call_mut(&mut self, key: &str) -> Option<&mut ToolCall> {
        self.turns
            .iter_mut()
            .rev()
            .flat_map(|turn| turn.parts.iter_mut().rev())
            .find_map(|part| match part {
                Part::ToolCall(call) if call.key == key => Some(call),
                _ => None,
            })
    }

    /// Text of the first user Turn, for previews and titles. A bare slash
    /// command such as `/model` gives way to the first real prompt after it.
    pub fn first_user_text(&self) -> Option<&str> {
        let mut prompts = self
            .turns
            .iter()
            .filter(|turn| turn.role == Role::User)
            .flat_map(|turn| turn.parts.iter())
            .filter_map(non_empty_text);
        let first = prompts.next()?;
        if !is_bare_command(first) {
            return Some(first);
        }
        prompts.find(|text| !is_bare_command(text)).or(Some(first))
    }

    pub fn last_assistant_text(&self) -> Option<&str> {
        self.turns
            .iter()
            .rev()
            .filter(|turn| turn.role == Role::Assistant)
            .flat_map(|turn| turn.parts.iter().rev())
            .find_map(non_empty_text)
    }

    /// Searchable text of the whole Transcript: prose, thinking and Tool call
    /// inputs, but not Tool call output.
    pub fn searchable_text(&self) -> impl Iterator<Item = &str> {
        self.turns
            .iter()
            .flat_map(|turn| turn.parts.iter())
            .flat_map(|part| -> Box<dyn Iterator<Item = &str> + '_> {
                match part {
                    Part::Text { text, .. }
                    | Part::Thinking { text, .. }
                    | Part::Notice { text, .. } => Box::new(std::iter::once(text.as_str())),
                    Part::ToolCall(call) => Box::new(
                        std::iter::once(call.target.as_str()).chain(call.edits.iter().flat_map(
                            |edit| -> Box<dyn Iterator<Item = &str> + '_> {
                                match &edit.change {
                                    EditChange::Replace { new, .. } => {
                                        Box::new(std::iter::once(new.as_str()))
                                    }
                                    EditChange::Write { content } => {
                                        Box::new(std::iter::once(content.as_str()))
                                    }
                                    EditChange::Diff { unified } => {
                                        Box::new(std::iter::once(unified.as_str()))
                                    }
                                    EditChange::Delete => Box::new(std::iter::empty()),
                                }
                            },
                        )),
                    ),
                }
            })
    }
}

fn non_empty_text(part: &Part) -> Option<&str> {
    match part {
        Part::Text { text, .. } if !text.trim().is_empty() => Some(text.as_str()),
        _ => None,
    }
}

/// Accumulates Parts into Turns, merging consecutive Parts of the same role.
fn is_bare_command(text: &str) -> bool {
    let text = text.trim();
    text.starts_with('/') && !text.contains(char::is_whitespace)
}

#[derive(Debug, Clone, Default)]
pub struct TranscriptBuilder {
    transcript: Transcript,
}

impl TranscriptBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, turn_key: &str, role: Role, meta: TurnMeta, part: Part) {
        match self.transcript.turns.last_mut() {
            Some(turn) if turn.role == role => {
                if turn.model.is_none() {
                    turn.model = meta.model;
                }
                if turn.timestamp_ms.is_none() {
                    turn.timestamp_ms = meta.timestamp_ms;
                }
                turn.parts.push(part);
            }
            _ => self.transcript.turns.push(Turn {
                key: turn_key.to_string(),
                role,
                model: meta.model,
                timestamp_ms: meta.timestamp_ms,
                parts: vec![part],
                usage_records: Vec::new(),
            }),
        }
    }

    pub fn tool_call_mut(&mut self, key: &str) -> Option<&mut ToolCall> {
        self.transcript.tool_call_mut(key)
    }

    pub fn tool_call_for_child_mut(&mut self, child_id: &str) -> Option<&mut ToolCall> {
        self.transcript
            .turns
            .iter_mut()
            .rev()
            .flat_map(|turn| turn.parts.iter_mut().rev())
            .find_map(|part| match part {
                Part::ToolCall(call)
                    if call
                        .child
                        .as_ref()
                        .is_some_and(|child| child.id == child_id) =>
                {
                    Some(call)
                }
                _ => None,
            })
    }

    pub fn add_usage(&mut self, usage: TokenUsage) {
        self.add_usage_for_model(None, usage, None);
    }

    pub fn add_usage_for_model(
        &mut self,
        model: Option<String>,
        usage: TokenUsage,
        context_tokens: Option<u64>,
    ) {
        self.transcript
            .usage
            .get_or_insert_with(TokenUsage::default)
            .add(usage);
        if !usage.is_empty() {
            self.transcript.usage_records.push(UsageRecord {
                model,
                usage,
                context_tokens,
            });
        }
    }

    pub fn add_response_usage(
        &mut self,
        model: Option<String>,
        usage: TokenUsage,
        context_tokens: Option<u64>,
    ) {
        if usage.is_empty() {
            return;
        }
        let record = UsageRecord {
            model,
            usage,
            context_tokens,
        };
        self.transcript
            .usage
            .get_or_insert_with(TokenUsage::default)
            .add(usage);
        self.transcript.usage_records.push(record.clone());
        if let Some(turn) = self
            .transcript
            .turns
            .last_mut()
            .filter(|turn| turn.role == Role::Assistant)
        {
            turn.usage_records.push(record);
        }
    }

    pub fn clear_response_usage(&mut self) {
        for turn in &mut self.transcript.turns {
            turn.usage_records.clear();
        }
    }

    pub fn set_usage(&mut self, usage: TokenUsage) {
        self.transcript.usage = Some(usage);
    }

    pub fn set_usage_records(&mut self, usage: TokenUsage, records: Vec<UsageRecord>) {
        self.transcript.usage = Some(usage);
        self.transcript.usage_records = records;
    }

    pub fn set_usage_for_model(
        &mut self,
        model: Option<String>,
        usage: TokenUsage,
        context_tokens: Option<u64>,
    ) {
        self.set_usage(usage);
        if !usage.is_empty() {
            self.transcript.usage_records.push(UsageRecord {
                model,
                usage,
                context_tokens,
            });
        }
    }

    pub fn has_turns(&self) -> bool {
        !self.transcript.turns.is_empty()
    }

    pub fn finish(mut self) -> Transcript {
        if self.transcript.usage.is_some_and(|usage| usage.is_empty()) {
            self.transcript.usage = None;
        }
        self.transcript
    }
}

#[derive(Debug, Clone, Default)]
pub struct TurnMeta {
    pub model: Option<String>,
    pub timestamp_ms: Option<i64>,
}

/// Category of a Tool call from its Harness-specific name and input.
pub fn classify_tool(name: &str, input: &Value) -> ToolKind {
    let normalized = name.to_ascii_lowercase();
    match normalized.as_str() {
        "read" | "notebookread" | "view" | "webfetch" | "view_image" | "readfile" | "read_file" => {
            ToolKind::Read
        }
        "grep" | "glob" | "ls" | "list" | "websearch" | "web_search" | "codebase_search"
        | "find" | "search" => ToolKind::Search,
        "edit" | "multiedit" | "write" | "notebookedit" | "create" | "applypatch"
        | "apply_patch" | "patch" | "str_replace_editor" | "write_file" | "edit_file" => {
            ToolKind::Edit
        }
        "task" | "agent" | "spawn_agent" | "subagent" => ToolKind::SubAgent,
        "bash" | "shell" | "exec_command" | "execute" | "local_shell" | "run_command" | "exec" => {
            command_target(input)
                .map(|command| classify_shell_command(&command))
                .unwrap_or(ToolKind::Command)
        }
        _ => ToolKind::Other,
    }
}

/// Shell commands that only read or search are not really "commands" to the
/// reader of a Transcript; this mirrors Codex's own `parsed_cmd` buckets.
pub fn classify_shell_command(command: &str) -> ToolKind {
    let script = unwrap_shell(command);
    let segments: Vec<&str> = script
        .split(['|', ';'])
        .flat_map(|s| s.split("&&"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let kinds: Vec<ToolKind> = segments
        .iter()
        .filter_map(|segment| {
            let program = segment
                .split_whitespace()
                .find(|word| !word.contains('='))?
                .rsplit('/')
                .next()?;
            Some(match program {
                "cd" | "echo" | "true" | "export" => return None,
                "cat" | "head" | "tail" | "less" | "more" | "bat" | "nl" | "wc" | "stat"
                | "file" | "sed"
                    if !segment.contains(" -i") =>
                {
                    ToolKind::Read
                }
                "rg" | "grep" | "ag" | "fd" | "find" | "ls" | "tree" | "eza" | "exa" | "git"
                    if is_read_only_git_or_search(program, segment) =>
                {
                    ToolKind::Search
                }
                _ => ToolKind::Command,
            })
        })
        .collect();
    if kinds.is_empty() || kinds.contains(&ToolKind::Command) {
        ToolKind::Command
    } else if kinds.contains(&ToolKind::Search) {
        ToolKind::Search
    } else {
        ToolKind::Read
    }
}

fn is_read_only_git_or_search(program: &str, segment: &str) -> bool {
    if program != "git" {
        return true;
    }
    let sub = segment.split_whitespace().nth(1).unwrap_or("");
    matches!(
        sub,
        "grep" | "ls-files" | "log" | "show" | "status" | "diff" | "blame"
    )
}

/// Strip `bash -lc '…'`-style wrappers so classification and display see the
/// actual script.
pub fn unwrap_shell(command: &str) -> &str {
    let trimmed = command.trim();
    for prefix in [
        "/bin/zsh -lc ",
        "/bin/bash -lc ",
        "bash -lc ",
        "zsh -lc ",
        "sh -c ",
    ] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let rest = rest.trim();
            return rest
                .strip_prefix('\'')
                .and_then(|r| r.strip_suffix('\''))
                .or_else(|| rest.strip_prefix('"').and_then(|r| r.strip_suffix('"')))
                .unwrap_or(rest);
        }
    }
    trimmed
}

fn command_target(input: &Value) -> Option<String> {
    match input.get("command").or_else(|| input.get("cmd")) {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Array(parts)) => {
            let words: Vec<&str> = parts.iter().filter_map(Value::as_str).collect();
            if words.len() == 3 && matches!(words[1], "-lc" | "-c") {
                Some(words[2].to_string())
            } else {
                Some(words.join(" "))
            }
        }
        _ => None,
    }
}

/// The most useful single-line description of what a Tool call acted on.
pub fn tool_target(input: &Value) -> String {
    if let Some(command) = command_target(input) {
        return first_line(unwrap_shell(&command));
    }
    const KEYS: [&str; 12] = [
        "file_path",
        "filePath",
        "notebook_path",
        "pattern",
        "query",
        "path",
        "url",
        "description",
        "prompt",
        "task_name",
        "name",
        "subject",
    ];
    KEYS.iter()
        .find_map(|key| input.get(*key).and_then(Value::as_str))
        .map(first_line)
        .unwrap_or_default()
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").trim().to_string()
}

fn edits_from_input(name: &str, input: &Value) -> Vec<FileEdit> {
    let path = input
        .get("file_path")
        .or_else(|| input.get("filePath"))
        .or_else(|| input.get("path"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let text = |key: &str| input.get(key).and_then(Value::as_str).map(str::to_string);
    match name.to_ascii_lowercase().as_str() {
        "edit" | "str_replace_editor" | "edit_file" => match (
            text("old_string").or_else(|| text("oldString")),
            text("new_string").or_else(|| text("newString")),
        ) {
            (Some(old), Some(new)) => vec![FileEdit {
                path,
                change: EditChange::Replace { old, new },
            }],
            _ => Vec::new(),
        },
        "multiedit" => input
            .get("edits")
            .and_then(Value::as_array)
            .map(|edits| {
                edits
                    .iter()
                    .filter_map(|edit| {
                        Some(FileEdit {
                            path: path.clone(),
                            change: EditChange::Replace {
                                old: edit.get("old_string")?.as_str()?.to_string(),
                                new: edit.get("new_string")?.as_str()?.to_string(),
                            },
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        "write" | "create" | "write_file" => text("content")
            .map(|content| {
                vec![FileEdit {
                    path,
                    change: EditChange::Write { content },
                }]
            })
            .unwrap_or_default(),
        "apply_patch" | "applypatch" | "patch" => text("input")
            .or_else(|| text("patch"))
            .or_else(|| text("patchText"))
            .map(|patch| edits_from_apply_patch(&patch))
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Split a Codex-style `*** Begin Patch` envelope into per-file edits.
pub fn edits_from_apply_patch(patch: &str) -> Vec<FileEdit> {
    let mut edits: Vec<FileEdit> = Vec::new();
    let mut current: Option<(String, bool, String)> = None;
    let flush = |current: &mut Option<(String, bool, String)>, edits: &mut Vec<FileEdit>| {
        if let Some((path, is_delete, body)) = current.take() {
            let change = if is_delete {
                EditChange::Delete
            } else {
                EditChange::Diff { unified: body }
            };
            edits.push(FileEdit { path, change });
        }
    };
    for line in patch.lines() {
        let header = ["*** Update File: ", "*** Add File: ", "*** Delete File: "]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix).map(|path| (*prefix, path)));
        if let Some((prefix, path)) = header {
            flush(&mut current, &mut edits);
            current = Some((
                path.trim().to_string(),
                prefix.contains("Delete"),
                String::new(),
            ));
        } else if line.starts_with("*** ") {
            continue;
        } else if let Some((_, _, body)) = current.as_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    flush(&mut current, &mut edits);
    edits
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classifies_claude_tools_by_name() {
        assert_eq!(classify_tool("Read", &json!({})), ToolKind::Read);
        assert_eq!(classify_tool("Grep", &json!({})), ToolKind::Search);
        assert_eq!(classify_tool("MultiEdit", &json!({})), ToolKind::Edit);
        assert_eq!(classify_tool("Task", &json!({})), ToolKind::SubAgent);
        assert_eq!(classify_tool("TodoWrite", &json!({})), ToolKind::Other);
    }

    #[test]
    fn classifies_shell_commands_that_only_read_or_search() {
        assert_eq!(classify_shell_command("cat src/main.rs"), ToolKind::Read);
        assert_eq!(
            classify_shell_command("cd /repo && rg -n foo src | head -20"),
            ToolKind::Search
        );
        assert_eq!(
            classify_shell_command("/bin/zsh -lc 'sed -n 1,40p lib.rs'"),
            ToolKind::Read
        );
        assert_eq!(classify_shell_command("cargo test"), ToolKind::Command);
        assert_eq!(
            classify_shell_command("sed -i '' s/a/b/ f.txt"),
            ToolKind::Command
        );
        assert_eq!(classify_shell_command("git commit -m x"), ToolKind::Command);
        assert_eq!(
            classify_shell_command("git log --oneline"),
            ToolKind::Search
        );
    }

    #[test]
    fn bash_tool_kind_follows_its_command() {
        let kind = classify_tool("Bash", &json!({"command": "ls -la"}));
        assert_eq!(kind, ToolKind::Search, "ls only lists");
    }

    #[test]
    fn target_prefers_command_then_path() {
        assert_eq!(
            tool_target(&json!({"command": ["bash", "-lc", "cargo build\necho done"]})),
            "cargo build"
        );
        assert_eq!(tool_target(&json!({"file_path": "/a/b.rs"})), "/a/b.rs");
    }

    #[test]
    fn edit_input_becomes_replace_with_stats() {
        let call = ToolCall::new(
            "t1",
            "Edit",
            json!({"file_path": "a.rs", "old_string": "a\nb\n", "new_string": "a\nc\nd\n"}),
        );
        assert_eq!(call.edits.len(), 1);
        assert_eq!(call.diff_stats(), (2, 1));
    }

    #[test]
    fn apply_patch_splits_files() {
        let patch = "*** Begin Patch\n*** Update File: a.rs\n@@\n-x\n+y\n*** Delete File: b.rs\n*** End Patch\n";
        let edits = edits_from_apply_patch(patch);
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[0].path, "a.rs");
        assert_eq!(edits[0].change.line_stats(), (1, 1));
        assert_eq!(edits[1].change, EditChange::Delete);
    }

    #[test]
    fn builder_merges_consecutive_parts_of_one_role() {
        let mut builder = TranscriptBuilder::new();
        let text = |key: &str| Part::Text {
            key: key.into(),
            text: key.into(),
        };
        builder.push("u1", Role::User, TurnMeta::default(), text("a"));
        builder.push("a1", Role::Assistant, TurnMeta::default(), text("b"));
        builder.push("a2", Role::Assistant, TurnMeta::default(), text("c"));
        let transcript = builder.finish();
        assert_eq!(transcript.turns.len(), 2, "two roles, two turns");
        assert_eq!(transcript.turns[1].parts.len(), 2);
        assert_eq!(transcript.turns[1].key, "a1");
    }
}
