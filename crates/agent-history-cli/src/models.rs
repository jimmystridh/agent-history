use agent_history_lib::{short_path, Harness, Part, Role, TokenUsage, ToolStatus, Turn};
use anyhow::Result;
use serde::Serialize;

use crate::output::Formattable;

#[derive(Debug, Clone, Serialize)]
pub struct ConversationItem {
    pub id: String,
    pub harness: Harness,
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
    pub archived: bool,
    pub is_mission: bool,
    pub starred: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConversationListOutput {
    pub total: usize,
    pub conversations: Vec<ConversationItem>,
}

impl Formattable for ConversationListOutput {
    fn format_markdown(&self) -> Result<String> {
        let mut out = String::new();
        out.push_str(&format!("# Conversations ({})\n\n", self.total));

        for conv in &self.conversations {
            let path_display = conv
                .path
                .as_ref()
                .map(|p| short_path(p))
                .unwrap_or_else(|| "(no path)".into());

            let title_display = conv
                .custom_title
                .as_ref()
                .or(conv.summary.as_ref())
                .map(|s| truncate_str(s, 60))
                .unwrap_or_else(|| "(no title)".into());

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
            out.push_str(&format!("## {heading}\n\n"));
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
    pub path: Option<String>,
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_branch: Option<String>,
    pub match_context: Option<String>,
    pub archived: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchOutput {
    pub query: String,
    pub total: usize,
    pub results: Vec<SearchResultItem>,
}

impl Formattable for SearchOutput {
    fn format_markdown(&self) -> Result<String> {
        let mut out = String::new();
        out.push_str(&format!(
            "# Search Results for \"{}\"\n\nFound {} matches\n\n",
            self.query, self.total
        ));

        for result in &self.results {
            let path_display = result
                .path
                .as_ref()
                .map(|p| short_path(p))
                .unwrap_or_else(|| "(no path)".into());

            let archived_marker = if result.archived { " [archived]" } else { "" };
            let branch_marker = result
                .git_branch
                .as_ref()
                .map(|b| format!(" ({})", b))
                .unwrap_or_default();

            out.push_str(&format!(
                "## [{}] {}{}{}\n\n",
                result.harness.badge(),
                result.id,
                archived_marker,
                branch_marker
            ));
            out.push_str(&format!("**Harness:** {}\n", result.harness.label()));
            out.push_str(&format!("**Path:** {}\n", path_display));

            if let Some(title) = &result.custom_title {
                out.push_str(&format!("**Title:** {}\n", title));
            } else if let Some(summary) = &result.summary {
                out.push_str(&format!("**Summary:** {}\n", summary));
            }

            if let Some(context) = &result.match_context {
                out.push_str(&format!("\n> {}\n", context));
            }

            out.push('\n');
        }

        Ok(out)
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
pub struct LabelsOutput {
    pub labels: Vec<LabelItem>,
}

impl Formattable for LabelsOutput {
    fn format_markdown(&self) -> Result<String> {
        let mut out = format!("# Labels ({})\n\n", self.labels.len());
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
