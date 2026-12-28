use agent_history_lib::{EditChange, Part, Role, ToolCall, ToolStatus, Transcript};
use once_cell::sync::Lazy;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::collections::HashSet;
use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, Style as SyntectStyle, Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};

use crate::theme;

static SYNTAX_SET: Lazy<SyntaxSet> = Lazy::new(SyntaxSet::load_defaults_newlines);
static SYNTAX_THEME: Lazy<Theme> = Lazy::new(|| {
    let mut themes = ThemeSet::load_defaults();
    themes
        .themes
        .remove("base16-ocean.dark")
        .or_else(|| themes.themes.remove("Solarized (dark)"))
        .or_else(|| themes.themes.into_values().next())
        .expect("syntect default themes available")
});

const CODE_INDENT: &str = "     ";

/// One rendered block of the TUI conversation view.
struct Block {
    kind: BlockKind,
    content: String,
    model: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    User,
    Assistant,
    ToolOutput,
}

fn blocks(transcript: &Transcript) -> Vec<Block> {
    let mut out = Vec::new();
    for turn in &transcript.turns {
        let kind = match turn.role {
            Role::User => BlockKind::User,
            Role::Assistant => BlockKind::Assistant,
        };
        for part in &turn.parts {
            let block = |kind, content: String| Block {
                kind,
                content,
                model: turn.model.clone(),
            };
            match part {
                Part::Answer {
                    question, answer, ..
                } => out.push(block(kind, format!("> {question}\n\n{answer}"))),
                Part::Text { text, .. } => out.push(block(kind, text.clone())),
                Part::Thinking { text, .. } => out.push(block(kind, format!("💭 {text}"))),
                Part::Notice { text, .. } => out.push(block(kind, format!("· {text}"))),
                Part::ToolCall(call) => {
                    out.push(block(BlockKind::Assistant, tool_call_text(call)));
                    if let Some(output) = &call.output {
                        out.push(block(
                            BlockKind::ToolOutput,
                            format!("````\n{output}\n````"),
                        ));
                    }
                }
            }
        }
    }
    out
}

fn tool_call_text(call: &ToolCall) -> String {
    let status = match call.status {
        ToolStatus::Failed => " ✗",
        ToolStatus::Running => " …",
        ToolStatus::Succeeded => "",
    };
    let status = call.exit_code.map_or_else(
        || status.to_owned(),
        |code| format!("{status} · exit {code}"),
    );
    let mut text = format!("▶ {}: {}{}\n", call.name, call.target, status);
    for edit in &call.edits {
        text.push_str(&format!("\n{}\n```diff\n", edit.path));
        match &edit.change {
            EditChange::Replace { old, new } => {
                for change in similar::TextDiff::from_lines(old, new).iter_all_changes() {
                    let sign = match change.tag() {
                        similar::ChangeTag::Delete => '-',
                        similar::ChangeTag::Insert => '+',
                        similar::ChangeTag::Equal => ' ',
                    };
                    text.push(sign);
                    text.push_str(change.value());
                    if !change.value().ends_with('\n') {
                        text.push('\n');
                    }
                }
            }
            EditChange::Write { content } => {
                for line in content.lines() {
                    text.push('+');
                    text.push_str(line);
                    text.push('\n');
                }
            }
            EditChange::Diff { unified } => text.push_str(unified),
            EditChange::Delete => text.push_str("(deleted)\n"),
        }
        text.push_str("```\n");
    }
    text
}

pub(crate) fn render_message_lines(
    transcript: &Transcript,
    show_tools: bool,
    expand_tools: bool,
) -> (Vec<Line<'static>>, Vec<String>) {
    let mut lines = Vec::new();
    let mut text = Vec::new();
    for block in blocks(transcript) {
        let (mut block_lines, mut block_text) = lines_for_block(&block, show_tools, expand_tools);
        lines.append(&mut block_lines);
        text.append(&mut block_text);
    }
    (lines, text)
}

pub(crate) fn first_nonempty_text(transcript: &Transcript) -> Option<String> {
    transcript
        .last_assistant_text()
        .or_else(|| transcript.first_user_text())
        .map(|text| single_line_preview(text.trim(), 240))
}

pub(crate) fn single_line_preview(s: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = false;
    for ch in s.chars() {
        if ch == '\n' || ch == '\r' {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
            continue;
        }
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(ch);
            last_space = false;
        }
        if out.chars().count() >= max_chars {
            break;
        }
    }
    out.trim().to_string()
}

fn lines_for_block(
    msg: &Block,
    show_tools: bool,
    expand_tools: bool,
) -> (Vec<Line<'static>>, Vec<String>) {
    let mut out: Vec<Line> = Vec::new();
    let mut texts: Vec<String> = Vec::new();
    let trimmed = msg.content.trim();
    if trimmed.is_empty() {
        return (out, texts);
    }

    let is_tool = msg.kind == BlockKind::ToolOutput;

    if is_tool && !show_tools {
        return (out, texts);
    }

    let (prefix, title, header_text) = if msg.kind == BlockKind::User {
        (
            Span::styled("▸ ", Style::default().fg(theme::SUCCESS)),
            Span::styled(
                "You",
                Style::default()
                    .fg(theme::SUCCESS)
                    .add_modifier(Modifier::BOLD),
            ),
            "You:",
        )
    } else if is_tool {
        (
            Span::styled("◂ ", Style::default().fg(theme::MUTED)),
            Span::styled("Tool", Style::default().fg(theme::MUTED)),
            "Tool Result:",
        )
    } else {
        let speaker = msg.model.as_deref().unwrap_or("Agent");
        (
            Span::styled("◂ ", Style::default().fg(theme::INFO)),
            Span::styled(
                speaker.to_string(),
                Style::default()
                    .fg(theme::INFO)
                    .add_modifier(Modifier::BOLD),
            ),
            "Assistant:",
        )
    };

    out.push(Line::from(vec![
        prefix.clone(),
        title.clone(),
        Span::raw(":"),
    ]));
    texts.push(header_text.to_string());

    if is_tool && !expand_tools {
        let preview = tool_preview_summary(trimmed);
        let summary = format!("⋯ {}  (T to expand)", preview);
        out.push(Line::from(vec![
            Span::styled(
                CODE_INDENT.to_string(),
                Style::default().fg(theme::SURFACE_BORDER),
            ),
            Span::styled(summary.clone(), Style::default().fg(theme::MUTED_DIM)),
        ]));
        texts.push(format!("{}{}", CODE_INDENT, summary));
        return (out, texts);
    }

    let mut in_code = false;
    let mut code_buffer: Vec<String> = Vec::new();
    let mut code_lang: Option<String> = None;
    let mut fence_char: Option<char> = None;

    for raw_line in trimmed.lines() {
        let trimmed_line = raw_line.trim_start();
        if let Some((marker, fence_len)) = detect_code_fence(trimmed_line) {
            if in_code {
                if fence_char == Some(marker) {
                    push_code_block(
                        &mut out,
                        &mut texts,
                        &code_buffer,
                        code_lang.as_deref(),
                        is_tool,
                    );
                    code_buffer.clear();
                    code_lang = None;
                    fence_char = None;
                    in_code = false;
                    continue;
                }
            } else {
                in_code = true;
                fence_char = Some(marker);
                let info = trimmed_line[fence_len..].trim();
                if !info.is_empty() {
                    let lang = info.split_whitespace().next().unwrap_or(info);
                    code_lang = Some(lang.to_string());
                }
                continue;
            }
        }

        if in_code {
            code_buffer.push(raw_line.to_string());
        } else {
            texts.push(format!("{}{}", CODE_INDENT, raw_line));
            let mut spans = Vec::with_capacity(2);
            spans.push(Span::styled(
                CODE_INDENT.to_string(),
                Style::default().fg(theme::SURFACE_BORDER),
            ));
            let content_span = if is_tool {
                Span::styled(raw_line.to_string(), Style::default().fg(theme::MUTED))
            } else {
                Span::styled(raw_line.to_string(), Style::default().fg(theme::TEXT))
            };
            spans.push(content_span);
            out.push(Line::from(spans));
        }
    }

    if in_code {
        push_code_block(
            &mut out,
            &mut texts,
            &code_buffer,
            code_lang.as_deref(),
            is_tool,
        );
    }

    (out, texts)
}

fn detect_code_fence(line: &str) -> Option<(char, usize)> {
    let mut chars = line.chars();
    let first = chars.next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = line.chars().take_while(|c| *c == first).count();
    if count >= 3 {
        Some((first, count))
    } else {
        None
    }
}

fn push_code_block(
    out: &mut Vec<Line<'static>>,
    texts: &mut Vec<String>,
    code_buffer: &[String],
    lang_hint: Option<&str>,
    monochrome: bool,
) {
    if code_buffer.is_empty() {
        texts.push(CODE_INDENT.to_string());
        out.push(Line::from(vec![
            Span::styled(
                CODE_INDENT.to_string(),
                Style::default().fg(theme::SURFACE_BORDER),
            ),
            Span::raw(String::new()),
        ]));
        return;
    }

    let highlighted = highlight_code_block(code_buffer, lang_hint, monochrome);
    for line in highlighted {
        out.push(line);
    }
    for raw in code_buffer {
        texts.push(format!("{}{}", CODE_INDENT, raw));
    }
}

fn highlight_code_block(
    code_lines: &[String],
    lang_hint: Option<&str>,
    monochrome: bool,
) -> Vec<Line<'static>> {
    let syntax_set = &*SYNTAX_SET;
    let syntax = select_syntax(lang_hint, code_lines, syntax_set);
    let mut highlighter = HighlightLines::new(syntax, &SYNTAX_THEME);
    let mut result = Vec::with_capacity(code_lines.len());

    for line in code_lines {
        let mut spans = Vec::new();
        spans.push(Span::styled(
            CODE_INDENT.to_string(),
            Style::default().fg(theme::SURFACE_BORDER),
        ));

        if monochrome {
            if line.is_empty() {
                spans.push(Span::raw(String::new()));
            } else {
                spans.push(Span::styled(
                    line.to_string(),
                    Style::default().fg(theme::MUTED),
                ));
            }
            result.push(Line::from(spans));
            continue;
        }

        match highlighter.highlight_line(line, syntax_set) {
            Ok(ranges) => {
                if ranges.is_empty() {
                    spans.push(Span::raw(String::new()));
                } else {
                    for (style, piece) in ranges {
                        if piece.is_empty() {
                            continue;
                        }
                        spans.push(Span::styled(piece.to_string(), style_to_tui(style)));
                    }
                }
            }
            Err(_) => {
                spans.push(Span::raw(line.to_string()));
            }
        }

        result.push(Line::from(spans));
    }

    result
}

fn select_syntax<'a>(
    lang_hint: Option<&str>,
    code_lines: &[String],
    syntax_set: &'a SyntaxSet,
) -> &'a SyntaxReference {
    if let Some(token) = lang_hint {
        if let Some(syntax) = find_syntax_for_token(token, syntax_set) {
            return syntax;
        }
    }

    if let Some(line) = code_lines.iter().find(|line| !line.trim().is_empty()) {
        if let Some(syntax) = syntax_set.find_syntax_by_first_line(line) {
            return syntax;
        }
    }

    syntax_set.find_syntax_plain_text()
}

fn find_syntax_for_token<'a>(
    token: &str,
    syntax_set: &'a SyntaxSet,
) -> Option<&'a SyntaxReference> {
    let trimmed = token.trim_matches(|c: char| c == '{' || c == '}' || c == '`');
    if trimmed.is_empty() {
        return None;
    }

    let mut seen = HashSet::new();
    for candidate in language_candidates(trimmed) {
        if !seen.insert(candidate.clone()) {
            continue;
        }
        if let Some(syntax) = syntax_set.find_syntax_by_token(&candidate) {
            return Some(syntax);
        }
        if let Some(syntax) = syntax_set.find_syntax_by_extension(&candidate) {
            return Some(syntax);
        }
    }

    None
}

fn language_candidates(token: &str) -> Vec<String> {
    let mut candidates = Vec::new();
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return candidates;
    }

    candidates.push(trimmed.to_string());
    candidates.push(trimmed.to_lowercase());

    let sanitized = trimmed.trim_matches(|c: char| {
        !c.is_alphanumeric() && c != '+' && c != '#' && c != '.' && c != '_'
    });
    if !sanitized.is_empty() && sanitized != trimmed {
        candidates.push(sanitized.to_string());
        candidates.push(sanitized.to_lowercase());
    }

    if let Some(alias) = map_language_alias(trimmed) {
        candidates.push(alias.to_string());
    }
    if sanitized != trimmed {
        if let Some(alias) = map_language_alias(sanitized) {
            candidates.push(alias.to_string());
        }
    }

    if trimmed.contains('+') {
        candidates.push(trimmed.replace('+', "p"));
    }
    if trimmed.contains('#') {
        candidates.push(trimmed.replace('#', "sharp"));
    }
    if trimmed.contains('.') {
        candidates.push(
            trimmed
                .split('.')
                .next_back()
                .unwrap_or(trimmed)
                .to_string(),
        );
    }

    candidates
}

fn map_language_alias(token: &str) -> Option<&'static str> {
    let lower = token.to_lowercase();
    match lower.as_str() {
        "c++" | "cpp" => Some("cpp"),
        "c#" | "cs" | "csharp" => Some("csharp"),
        "shell" | "bash" | "sh" | "zsh" | "shell-session" => Some("bash"),
        "console" | "terminal" => Some("bash"),
        "powershell" | "ps" | "ps1" => Some("powershell"),
        "py" | "python" => Some("python"),
        "rb" | "ruby" => Some("ruby"),
        "js" | "javascript" | "mjs" | "cjs" => Some("javascript"),
        "ts" | "typescript" => Some("typescript"),
        "tsx" | "typescriptreact" => Some("tsx"),
        "jsx" => Some("jsx"),
        "rs" | "rust" => Some("rust"),
        "go" | "golang" => Some("go"),
        "kt" | "kotlin" => Some("kotlin"),
        "java" => Some("java"),
        "swift" => Some("swift"),
        "scala" => Some("scala"),
        "php" => Some("php"),
        "hs" | "haskell" => Some("haskell"),
        "erl" | "erlang" => Some("erlang"),
        "ex" | "elixir" => Some("elixir"),
        "html" | "htm" => Some("html"),
        "xml" => Some("xml"),
        "jsonl" | "json" => Some("json"),
        "yaml" | "yml" => Some("yaml"),
        "toml" => Some("toml"),
        "ini" | "cfg" => Some("ini"),
        "properties" | "props" => Some("properties"),
        "docker" | "dockerfile" => Some("dockerfile"),
        "make" | "makefile" => Some("makefile"),
        "cmake" => Some("cmake"),
        "gradle" => Some("groovy"),
        "sql" => Some("sql"),
        "diff" | "patch" => Some("diff"),
        "terraform" | "tf" => Some("terraform"),
        "proto" | "protobuf" => Some("proto"),
        "markdown" | "md" => Some("markdown"),
        "latex" | "tex" => Some("latex"),
        _ => None,
    }
}

fn style_to_tui(style: SyntectStyle) -> Style {
    let fg = style.foreground;
    let fg_color = if fg.a == 0 {
        theme::TEXT
    } else {
        Color::Rgb(fg.r, fg.g, fg.b)
    };

    let mut render_style = Style::default().fg(fg_color);
    let mut modifiers = Modifier::empty();
    if style.font_style.contains(FontStyle::BOLD) {
        modifiers |= Modifier::BOLD;
    }
    if style.font_style.contains(FontStyle::ITALIC) {
        modifiers |= Modifier::ITALIC;
    }
    if style.font_style.contains(FontStyle::UNDERLINE) {
        modifiers |= Modifier::UNDERLINED;
    }
    if !modifiers.is_empty() {
        render_style = render_style.add_modifier(modifiers);
    }

    render_style
}

fn tool_preview_summary(content: &str) -> String {
    content
        .lines()
        .map(str::trim)
        .find(|line| {
            !line.is_empty()
                && !line.starts_with("```")
                && !line.starts_with("<system-reminder>")
                && !line.starts_with("</system-reminder>")
        })
        .map(|line| single_line_preview(line, 120))
        .unwrap_or_else(|| String::from("tool output available"))
}

#[cfg(test)]
mod tests {
    use super::{first_nonempty_text, render_message_lines, tool_preview_summary};
    use agent_history_lib::{Part, Role, ToolCall, Transcript, Turn};

    fn turn(role: Role, parts: Vec<Part>) -> Turn {
        Turn {
            key: "k".into(),
            role,
            model: None,
            timestamp_ms: None,
            parts,
        }
    }

    fn text(text: &str) -> Part {
        Part::Text {
            key: text.into(),
            text: text.into(),
        }
    }

    #[test]
    fn preview_prefers_last_assistant_when_available() {
        let transcript = Transcript {
            turns: vec![
                turn(Role::User, vec![text("Warmup")]),
                turn(Role::Assistant, vec![text("Final assistant summary")]),
            ],
            usage: None,
        };

        let preview = first_nonempty_text(&transcript).expect("preview");

        assert_eq!(preview, "Final assistant summary");
    }

    #[test]
    fn tool_preview_skips_fences_and_uses_first_line() {
        let content = "````\n\nfirst line\nsecond line\n````";

        assert_eq!(tool_preview_summary(content), "first line");
    }

    #[test]
    fn tool_output_is_hidden_unless_tools_are_shown() {
        let mut call = ToolCall::new("t", "Bash", serde_json::json!({"command": "ls"}));
        call.finish(Some("out".into()), false);
        let transcript = Transcript {
            turns: vec![turn(Role::Assistant, vec![Part::ToolCall(call)])],
            usage: None,
        };

        let (_, hidden) = render_message_lines(&transcript, false, false);
        let (_, shown) = render_message_lines(&transcript, true, true);

        assert!(!hidden.iter().any(|line| line.contains("out")));
        assert!(shown.iter().any(|line| line.trim() == "out"));
    }
}
