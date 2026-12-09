use serde::{Deserialize, Serialize};

/// The agent harness that produced a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Harness {
    /// Claude Code (`~/.claude/projects`).
    Claude,
    /// OpenAI Codex CLI (`~/.codex/sessions`).
    Codex,
    /// Factory Droid (`~/.factory`): interactive sessions and missions.
    Droid,
    /// OpenCode (`~/.local/share/opencode`).
    Opencode,
    /// Google Antigravity IDE and `agy` CLI (`~/.gemini/antigravity*`).
    Antigravity,
}

impl Harness {
    /// Human-readable label shown in the UI.
    pub fn label(self) -> &'static str {
        match self {
            Harness::Claude => "Claude Code",
            Harness::Codex => "Codex",
            Harness::Droid => "Droid",
            Harness::Opencode => "OpenCode",
            Harness::Antigravity => "Antigravity",
        }
    }

    /// Short badge used in dense list rows.
    pub fn badge(self) -> &'static str {
        match self {
            Harness::Claude => "CC",
            Harness::Codex => "CX",
            Harness::Droid => "DR",
            Harness::Opencode => "OC",
            Harness::Antigravity => "AG",
        }
    }

    /// All harnesses in display order.
    pub fn all() -> &'static [Harness] {
        &[
            Harness::Claude,
            Harness::Codex,
            Harness::Droid,
            Harness::Opencode,
            Harness::Antigravity,
        ]
    }
}

impl std::fmt::Display for Harness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}
