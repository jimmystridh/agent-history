//! Standalone HTML export of a Transcript.

use pulldown_cmark::{html, Event, Options, Parser};
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::transcript::{Part, Role, ToolCall, ToolStatus, Transcript};

/// Writes `<dir>/conversation-<title>.html` and returns its path.
pub fn export_html(dir: &Path, title: &str, cwd: &str, transcript: &Transcript) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let file = dir.join(export_filename(title));
    fs::write(&file, render_html(title, cwd, transcript))?;
    Ok(file)
}

pub fn render_html(title: &str, cwd: &str, transcript: &Transcript) -> String {
    let mut body = String::new();
    for turn in &transcript.turns {
        let (class, heading) = match turn.role {
            Role::User => ("role-user", "You".to_string()),
            Role::Assistant => (
                "role-assistant",
                turn.model.clone().unwrap_or_else(|| "Agent".to_string()),
            ),
        };
        let heading = match turn
            .timestamp_ms
            .and_then(chrono::DateTime::from_timestamp_millis)
        {
            Some(time) => format!("{heading} · {}", time.format("%Y-%m-%d %H:%M UTC")),
            None => heading,
        };
        let mut content = String::new();
        for part in &turn.parts {
            match part {
                Part::Answer {
                    question, answer, ..
                } => content.push_str(&format!(
                    "<blockquote>{}</blockquote><p>{}</p>",
                    esc(question),
                    esc(answer)
                )),
                Part::Text { text, .. } => content.push_str(&md_to_html(text)),
                Part::Thinking { text, .. } => content.push_str(&format!(
                    "<details><summary>Thinking</summary>{}</details>",
                    md_to_html(text)
                )),
                Part::Notice { text, .. } => {
                    content.push_str(&format!("<p class=\"notice\">{}</p>", esc(text)))
                }
                Part::ToolCall(call) => content.push_str(&tool_call_html(call)),
            }
        }
        body.push_str(&format!(
            "<section class=\"msg {class}\"><h2>{}</h2><div class=\"content\">{content}</div></section>",
            esc(&heading)
        ));
    }

    format!("<!doctype html><html><head><meta charset='utf-8'><meta name='viewport' content='width=device-width, initial-scale=1'><title>{}</title><style>:root{{color-scheme:light dark}}body{{font-family:-apple-system,BlinkMacSystemFont,Segoe UI,Roboto,Helvetica,Arial,sans-serif;margin:0;padding:24px;line-height:1.6}}header{{position:sticky;top:0;background:var(--bg,#fff);padding:12px 0 16px 0}}h1{{margin:0 0 4px 0;font-size:20px}}.meta{{color:#666;font-size:12px;margin-bottom:12px}}.msg{{margin:14px 0;padding:12px;border-radius:8px;border:1px solid #ddd}}.role-user{{background:rgba(46,204,113,0.08)}}.role-assistant{{background:rgba(52,152,219,0.08)}}.msg h2{{margin:0 0 8px 0;font-size:14px}}.notice{{color:#888;font-style:italic}}.tool summary{{cursor:pointer;font-family:ui-monospace,Menlo,monospace;font-size:13px}}pre,code{{font-family:ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, Liberation Mono, Courier New, monospace}}pre{{background:#111;color:#eee;padding:12px;border-radius:6px;overflow:auto}}.content p{{margin:0 0 10px}}.content ul,.content ol{{padding-left:22px}}.content blockquote{{margin:8px 0;padding-left:10px;border-left:3px solid #ccc;color:#555}}</style></head><body><header><h1>{}</h1><div class='meta'>Path: {}</div></header>{}</body></html>", esc(title), esc(title), esc(cwd), body)
}

fn tool_call_html(call: &ToolCall) -> String {
    let status = match call.status {
        ToolStatus::Failed => " (failed)",
        ToolStatus::Running => " (running)",
        ToolStatus::Succeeded => "",
    };
    let status = call.exit_code.map_or_else(
        || status.to_owned(),
        |code| format!("{status} · exit {code}"),
    );
    let output = call.output.as_deref().unwrap_or("");
    let edits: String = call
        .edits
        .iter()
        .map(|edit| {
            let (added, removed) = edit.change.line_stats();
            format!(
                "<div class=\"edit\">{} +{added} \u{2212}{removed}</div>",
                esc(&edit.path)
            )
        })
        .collect();
    format!(
        "<details class=\"tool\"><summary>{}: {}{} ({} lines)</summary>{edits}<pre><code>{}</code></pre></details>",
        esc(&call.name),
        esc(&call.target),
        status,
        output.lines().count(),
        esc(output)
    )
}

fn export_filename(title: &str) -> String {
    format!("conversation-{}.html", safe_filename_component(title))
}

fn safe_filename_component(title: &str) -> String {
    const MAX_CHARS: usize = 96;

    let mut out = String::new();
    let mut last_separator = false;
    for ch in title.trim().chars() {
        let mapped = if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            ch
        } else if ch.is_whitespace() {
            '_'
        } else {
            '-'
        };

        let is_separator = matches!(mapped, '.' | '-' | '_');
        if is_separator && last_separator {
            continue;
        }
        out.push(mapped);
        last_separator = is_separator;

        if out.chars().count() >= MAX_CHARS {
            break;
        }
    }

    let trimmed = out.trim_matches(['.', '-', '_']).to_string();
    if trimmed.is_empty() {
        "untitled".to_string()
    } else {
        trimmed
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn md_to_html(s: &str) -> String {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_FOOTNOTES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_SMART_PUNCTUATION);

    let parser = Parser::new_ext(s, opts).map(|event| match event {
        Event::Html(html) | Event::InlineHtml(html) => Event::Text(html),
        event => event,
    });
    let mut buf = String::new();
    html::push_html(&mut buf, parser);
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_filename_keeps_readable_safe_titles() {
        assert_eq!(
            export_filename("abc def_123"),
            "conversation-abc_def_123.html"
        );
    }

    #[test]
    fn export_filename_removes_path_separators_and_control_chars() {
        assert_eq!(export_filename("../a/b\nc"), "conversation-a-b_c.html");
    }

    #[test]
    fn export_filename_falls_back_for_empty_titles() {
        assert_eq!(export_filename(" / "), "conversation-untitled.html");
    }

    #[test]
    fn esc_escapes_html_heading_content() {
        assert_eq!(esc("<model & \"x\">"), "&lt;model &amp; &quot;x&quot;&gt;");
    }

    #[test]
    fn md_to_html_escapes_raw_html_blocks() {
        let html = md_to_html("<script>alert('x')</script>");

        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;alert"));
    }

    #[test]
    fn md_to_html_escapes_inline_html() {
        let html = md_to_html("hello <span>world</span>");

        assert!(!html.contains("<span>"));
        assert!(html.contains("&lt;span&gt;world&lt;/span&gt;"));
    }
}
