use agent_history_lib::{short_path, Harness, Part, Role, TokenUsage, ToolStatus, Turn};
use anyhow::Result;
use serde::Serialize;

use crate::output::Formattable;

#[derive(Debug, Clone, Serialize)]
pub struct ConversationItem {
    pub id: String,
    pub harness: Harness,
    /// The name the desktop app shows for it.
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    /// Last activity, in milliseconds since the epoch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
    pub project: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_path: Option<String>,
    pub archived: bool,
    pub is_mission: bool,
    pub starred: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConversationListOutput {
    pub total: usize,
    /// Markdown output gets a heading per Project; JSON and TOON carry the
    /// Project on each conversation.
    #[serde(skip)]
    pub by_project: bool,
    pub conversations: Vec<ConversationItem>,
}

impl Formattable for ConversationListOutput {
    fn format_markdown(&self) -> Result<String> {
        let mut out = String::new();
        out.push_str(&format!("# Conversations ({})\n\n", self.total));

        let mut project = None;
        for conv in &self.conversations {
            if self.by_project && project != Some(&conv.project) {
                project = Some(&conv.project);
                let path = conv
                    .project_path
                    .as_deref()
                    .map(|path| format!(" ({})", short_path(path)))
                    .unwrap_or_default();
                out.push_str(&format!("## {}{path}\n\n", conv.project));
            }
            let path_display = conv
                .path
                .as_ref()
                .map(|p| short_path(p))
                .unwrap_or_else(|| "(no path)".into());

            let title_display = truncate_str(&conv.title, 60);

            let archived_marker = if conv.archived { " [archived]" } else { "" };
            let mission_marker = if conv.is_mission { " 🚀" } else { "" };
            let star_marker = if conv.starred { " ★" } else { "" };
            let label_marker: String = conv.labels.iter().map(|l| format!(" #{l}")).collect();
            let branch_marker = conv
                .git_branch
                .as_ref()
                .map(|b| format!(" ({})", b))
                .unwrap_or_default();

            out.push_str(&format!(
                "- **[{}] {}**{}{}{}{}{}\n  {}\n  {}\n\n",
                conv.harness.badge(),
                conv.id,
                star_marker,
                label_marker,
                archived_marker,
                mission_marker,
                branch_marker,
                path_display,
                title_display
            ));
        }

        Ok(out)
    }
}

fn truncate_str(s: &str, max_len: usize) -> String {
    let truncated: String = s.chars().take(max_len).collect();
    if s.chars().count() > max_len {
        format!("{}...", truncated)
    } else {
        truncated
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ConversationOutput {
    pub id: String,
    pub harness: Harness,
    pub path: Option<String>,
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsage>,
    pub turns: Vec<Turn>,
}

impl Formattable for ConversationOutput {
    fn format_markdown(&self) -> Result<String> {
        let mut out = String::new();

        let path_display = self
            .path
            .as_ref()
            .map(|p| short_path(p))
            .unwrap_or_else(|| "(no path)".into());

        out.push_str(&format!(
            "# [{}] Conversation: {}\n\n",
            self.harness.badge(),
            self.id
        ));
        out.push_str(&format!("**Harness:** {}\n", self.harness.label()));
        out.push_str(&format!("**Path:** {}\n", path_display));

        if let Some(summary) = &self.summary {
            out.push_str(&format!("**Summary:** {}\n", summary));
        }

        out.push_str("\n---\n\n");

        for turn in &self.turns {
            let heading = match turn.role {
                Role::User => "User",
                Role::Assistant => turn.model.as_deref().unwrap_or("Agent"),
            };
            if let Some(time) = turn
                .timestamp_ms
                .and_then(chrono::DateTime::from_timestamp_millis)
            {
                out.push_str(&format!(
                    "## {heading} · {}\n\n",
                    time.format("%Y-%m-%d %H:%M UTC")
                ));
            } else {
                out.push_str(&format!("## {heading}\n\n"));
            }
            for part in &turn.parts {
                out.push_str(&part_markdown(part));
                out.push_str("\n\n");
            }
        }

        Ok(out)
    }
}

fn part_markdown(part: &Part) -> String {
    match part {
        Part::Answer {
            question, answer, ..
        } => format!("> {}\n\n{answer}", question.replace('\n', "\n> ")),
        Part::Text { text, .. } => text.clone(),
        Part::Thinking { text, .. } => format!("> _Thinking:_ {}", text.replace('\n', "\n> ")),
        Part::Notice { text, .. } => format!("_{text}_"),
        Part::ToolCall(call) => {
            let status = match call.status {
                ToolStatus::Failed => " — failed",
                ToolStatus::Running => " — running",
                ToolStatus::Succeeded => "",
            };
            let mut out = format!("**{}** `{}`{}", call.name, call.target, status);
            if let Some(code) = call.exit_code {
                out.push_str(&format!(" · exit {code}"));
            }
            if let Some(output) = &call.output {
                out.push_str(&format!("\n\n```\n{}\n```", output.trim_end()));
            }
            out
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResultItem {
    pub id: String,
    pub harness: Harness,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub project: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
    pub archived: bool,
    /// Where the match is: the search index, or Tool call output.
    pub source: MatchSource,
    /// One line around the first match.
    pub snippet: String,
    /// Byte ranges of the matched text within `snippet`.
    pub matches: Vec<[usize; 2]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchSource {
    /// The search index found the query's words.
    Words,
    /// The semantic index found the session close in meaning.
    Meaning,
    WordsAndMeaning,
    ToolOutput,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchOutput {
    pub query: String,
    /// Matches found, before `--limit`.
    pub total: usize,
    pub results: Vec<SearchResultItem>,
    /// A suggestion shown after the results.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl Formattable for SearchOutput {
    fn format_markdown(&self) -> Result<String> {
        let mut out = format!(
            "# Search results for \"{}\"\n\n{}\n\n",
            self.query,
            match (self.total, self.results.len()) {
                (1, _) => "1 match".to_string(),
                (total, shown) if shown < total => format!("{total} matches, showing {shown}"),
                (total, _) => format!("{total} matches"),
            }
        );
        for result in &self.results {
            let archived = if result.archived { " [archived]" } else { "" };
            let by_meaning = match result.source {
                MatchSource::Meaning => " · similar in meaning",
                _ => "",
            };
            out.push_str(&format!(
                "## [{}] {}{archived}{by_meaning}\n\n",
                result.harness.badge(),
                result.title
            ));
            out.push_str(&format!("**Session:** {}\n", result.id));
            out.push_str(&format!(
                "**Project:** {}\n",
                result
                    .path
                    .as_deref()
                    .map(|path| format!("{} ({})", result.project, short_path(path)))
                    .unwrap_or_else(|| result.project.clone())
            ));
            out.push_str(&format!(
                "\n> {}\n\n",
                emphasise(&result.snippet, &result.matches)
            ));
        }
        if let Some(hint) = &self.hint {
            out.push_str(&format!("{hint}\n"));
        }
        Ok(out)
    }
}

/// `snippet` with each matched range in bold.
fn emphasise(snippet: &str, matches: &[[usize; 2]]) -> String {
    let mut out = String::new();
    let mut at = 0;
    for &[start, end] in matches {
        let in_bounds = at <= start
            && start < end
            && end <= snippet.len()
            && snippet.is_char_boundary(start)
            && snippet.is_char_boundary(end);
        if !in_bounds {
            continue;
        }
        out.push_str(&snippet[at..start]);
        out.push_str(&format!("**{}**", &snippet[start..end]));
        at = end;
    }
    out.push_str(&snippet[at..]);
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct ResumeOutput {
    pub id: String,
    pub harness: Harness,
    /// A line to paste into a shell.
    pub command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<String>,
    /// The terminal app it was opened in, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opened_in: Option<String>,
}

impl Formattable for ResumeOutput {
    fn format_markdown(&self) -> Result<String> {
        Ok(match &self.opened_in {
            Some(terminal) => format!("Resuming {} in {terminal}\n", self.id),
            None => format!("{}\n", self.command),
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportOutput {
    pub id: String,
    pub harness: Harness,
    pub title: String,
    pub file: String,
    pub opened: bool,
}

impl Formattable for ExportOutput {
    fn format_markdown(&self) -> Result<String> {
        Ok(format!(
            "# Exported\n\n**Session:** {}\n**File:** {}\n",
            self.id, self.file
        ))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ActionOutput {
    pub action: String,
    pub id: String,
    pub original_path: String,
    pub new_path: String,
}

impl Formattable for ActionOutput {
    fn format_markdown(&self) -> Result<String> {
        let mut out = String::new();
        out.push_str(&format!("# {}\n\n", self.action));
        out.push_str(&format!("**Session:** {}\n", self.id));
        out.push_str(&format!("**From:** {}\n", self.original_path));
        out.push_str(&format!("**To:** {}\n", self.new_path));
        Ok(out)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StarOutput {
    pub action: String,
    pub id: String,
    pub harness: Harness,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl Formattable for StarOutput {
    fn format_markdown(&self) -> Result<String> {
        let mut out = format!(
            "# {}\n\n**Session:** [{}] {}\n",
            self.action,
            self.harness.badge(),
            self.id
        );
        if let Some(title) = &self.title {
            out.push_str(&format!("**Title:** {title}\n"));
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LabelOutput {
    pub action: String,
    pub id: String,
    pub harness: Harness,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub labels: Vec<String>,
}

impl Formattable for LabelOutput {
    fn format_markdown(&self) -> Result<String> {
        let mut out = format!(
            "# {}\n\n**Session:** [{}] {}\n",
            self.action,
            self.harness.badge(),
            self.id
        );
        if let Some(title) = &self.title {
            out.push_str(&format!("**Title:** {title}\n"));
        }
        let labels = if self.labels.is_empty() {
            "(none)".to_string()
        } else {
            self.labels.join(", ")
        };
        out.push_str(&format!("**Labels:** {labels}\n"));
        Ok(out)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LabelItem {
    pub name: String,
    pub color: String,
    pub sessions: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SemanticOutput {
    /// What was just changed, if anything.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change: Option<String>,
    /// `on`, `off`, or `unavailable` (this build can't run the model).
    pub status: String,
    pub model: String,
    pub download_bytes: u64,
    /// Disk space the model and the semantic index take.
    pub disk_bytes: u64,
    /// Sessions and Passages embedded so far.
    pub sessions: usize,
    pub passages: usize,
}

impl Formattable for SemanticOutput {
    fn format_markdown(&self) -> Result<String> {
        let mut out = self
            .change
            .as_ref()
            .map(|change| format!("{change}\n\n"))
            .unwrap_or_default();
        let megabytes = crate::commands::semantic::megabytes;
        match self.status.as_str() {
            "on" => out.push_str(&format!(
                "Semantic search is on: searches also find sessions by meaning, in Swedish and English.\n\n\
                 - Model: {} (runs on this machine; nothing is sent anywhere)\n\
                 - Embedded: {} sessions ({} passages)\n\
                 - Disk: {}\n\n\
                 `ah semantic off` deletes the model and index.\n",
                self.model,
                self.sessions,
                self.passages,
                megabytes(self.disk_bytes)
            )),
            "off" => out.push_str(&format!(
                "Semantic search is off.\n\n\
                 `ah semantic on` downloads a {} model once and embeds your sessions on this \
                 machine, so searches also find sessions by meaning, in Swedish and English. \
                 Nothing is sent anywhere.\n",
                megabytes(self.download_bytes)
            )),
            _ => out.push_str(
                "Semantic search isn't available in this build of agent-history.\n",
            ),
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LabelsOutput {
    /// What was just changed, if anything.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change: Option<String>,
    pub labels: Vec<LabelItem>,
}

impl Formattable for LabelsOutput {
    fn format_markdown(&self) -> Result<String> {
        let mut out = self
            .change
            .as_ref()
            .map(|change| format!("{change}\n\n"))
            .unwrap_or_default();
        out.push_str(&format!("# Labels ({})\n\n", self.labels.len()));
        for label in &self.labels {
            out.push_str(&format!(
                "- **{}** ({}): {} session{}\n",
                label.name,
                label.color,
                label.sessions,
                if label.sessions == 1 { "" } else { "s" }
            ));
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TransferOutput {
    pub action: String,
    pub source_id: String,
    pub new_id: String,
    pub source_harness: Harness,
    pub target_harness: Harness,
    pub original_path: String,
    pub new_path: String,
    pub message_count: usize,
    /// For a copy into the Claude desktop app: whether the app was asked to
    /// take it in, or why it couldn't be.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desktop_app: Option<String>,
}

impl Formattable for TransferOutput {
    fn format_markdown(&self) -> Result<String> {
        let mut out = String::new();
        out.push_str("# Transferred\n\n");
        out.push_str(&format!("**Session:** {}\n", self.source_id));
        out.push_str(&format!("**New session:** {}\n", self.new_id));
        out.push_str(&format!(
            "**From:** {} ({})\n",
            self.source_harness.label(),
            self.original_path
        ));
        out.push_str(&format!(
            "**To:** {} ({})\n",
            self.target_harness.label(),
            self.new_path
        ));
        out.push_str(&format!("**Messages:** {}\n", self.message_count));
        if let Some(desktop_app) = &self.desktop_app {
            out.push_str(&format!("**Claude desktop app:** {desktop_app}\n"));
        }
        Ok(out)
    }
}
