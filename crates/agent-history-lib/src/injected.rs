//! User-role records that a Harness wrote, not the person: slash-command
//! wrappers, shell escapes, command output, background-task notices and
//! injected context. Each becomes the prompt the person typed, a Notice, or
//! nothing.

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum UserRecord {
    Prompt(String),
    Notice(String),
    Hidden,
}

const HIDDEN_PREFIXES: [&str; 7] = [
    "<local-command-caveat>",
    "<artifact-content-authored-by-others",
    "<user-prompt-submit-hook>",
    "<environment_context>",
    "<user_instructions>",
    "# AGENTS.md instructions",
    "<turn_aborted>",
];

pub(crate) fn classify(text: &str) -> UserRecord {
    let text = strip_leading_reminders(text);
    if text.is_empty()
        || HIDDEN_PREFIXES
            .iter()
            .any(|prefix| text.starts_with(prefix))
    {
        return UserRecord::Hidden;
    }
    if text.starts_with("<command-name>") || text.starts_with("<command-message>") {
        return slash_command(text);
    }
    if text.starts_with("<local-command-stdout>") || text.starts_with("<local-command-stderr>") {
        return notice([
            inner(text, "local-command-stdout"),
            inner(text, "local-command-stderr"),
        ]);
    }
    if let Some(command) = inner(text, "bash-input").filter(|_| text.starts_with("<bash-input>")) {
        return UserRecord::Prompt(format!("! {}", command.trim()));
    }
    if text.starts_with("<bash-stdout>") || text.starts_with("<bash-stderr>") {
        return notice([inner(text, "bash-stdout"), inner(text, "bash-stderr")]);
    }
    if text.starts_with("<task-notification>") {
        let summary = inner(text, "summary").or_else(|| inner(text, "status"));
        return UserRecord::Notice(match summary.map(str::trim) {
            Some(summary) if !summary.is_empty() => format!("Background task: {summary}"),
            _ => "Background task finished".to_string(),
        });
    }
    if text.contains("<pasted_content") {
        return prompt(&strip_tags(text, "pasted_content"));
    }
    UserRecord::Prompt(text.to_string())
}

/// `/name args`, as the person typed it.
fn slash_command(text: &str) -> UserRecord {
    let Some(name) = inner(text, "command-name").map(str::trim) else {
        return UserRecord::Hidden;
    };
    let args = inner(text, "command-args").map(str::trim).unwrap_or("");
    let name = if name.starts_with('/') {
        name.to_string()
    } else {
        format!("/{name}")
    };
    prompt(&format!("{name} {args}"))
}

fn prompt(text: &str) -> UserRecord {
    let text = text.trim();
    if text.is_empty() {
        UserRecord::Hidden
    } else {
        UserRecord::Prompt(text.to_string())
    }
}

fn notice<const N: usize>(streams: [Option<&str>; N]) -> UserRecord {
    let text: Vec<&str> = streams
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if text.is_empty() {
        UserRecord::Hidden
    } else {
        UserRecord::Notice(text.join("\n"))
    }
}

fn strip_leading_reminders(text: &str) -> &str {
    let mut text = text.trim_start();
    while text.starts_with("<system-reminder>") {
        match text.find("</system-reminder>") {
            Some(end) => text = text[end + "</system-reminder>".len()..].trim_start(),
            None => return "",
        }
    }
    text.trim_end()
}

/// The text between `<tag…>` and `</tag>`.
fn inner<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = text.find(&format!("<{tag}"))?;
    let start = open + text[open..].find('>')? + 1;
    let end = text[start..]
        .find(&format!("</{tag}>"))
        .map_or(text.len(), |end| start + end);
    Some(&text[start..end])
}

fn strip_tags(text: &str, tag: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
    loop {
        let next = [rest.find(&open), rest.find(&close)]
            .into_iter()
            .flatten()
            .min();
        let Some(at) = next else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..at]);
        match rest[at..].find('>') {
            Some(end) => rest = &rest[at + end + 1..],
            None => return out,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt_of(text: &str) -> UserRecord {
        UserRecord::Prompt(text.to_string())
    }

    #[test]
    fn slash_commands_read_as_typed() {
        let invoked = "<command-message>grill-with-docs</command-message>\n<command-name>/grill-with-docs</command-name>\n<command-args>Use Rune</command-args>";
        assert_eq!(classify(invoked), prompt_of("/grill-with-docs Use Rune"));
        let bare = "<command-name>/model</command-name>\n  <command-message>model</command-message>\n  <command-args></command-args>";
        assert_eq!(classify(bare), prompt_of("/model"));
    }

    #[test]
    fn command_output_becomes_a_notice() {
        assert_eq!(
            classify("<local-command-stdout>Set model to Opus</local-command-stdout>"),
            UserRecord::Notice("Set model to Opus".into())
        );
        assert_eq!(
            classify("<local-command-stdout></local-command-stdout>"),
            UserRecord::Hidden
        );
        assert_eq!(
            classify("<bash-stdout>/Users/me</bash-stdout><bash-stderr></bash-stderr>"),
            UserRecord::Notice("/Users/me".into())
        );
    }

    #[test]
    fn shell_escapes_keep_their_bang() {
        assert_eq!(classify("<bash-input>pwd</bash-input>"), prompt_of("! pwd"));
    }

    #[test]
    fn task_notifications_summarise() {
        let note = "<task-notification>\n<task-id>a1</task-id>\n<status>completed</status>\n<summary>Build finished</summary>\n</task-notification>";
        assert_eq!(
            classify(note),
            UserRecord::Notice("Background task: Build finished".into())
        );
    }

    #[test]
    fn pasted_content_keeps_the_text() {
        let pasted = "<pasted_content id=\"85bf\">\nfix this crash\n</pasted_content>\nplease";
        assert_eq!(classify(pasted), prompt_of("fix this crash\n\nplease"));
    }

    #[test]
    fn injected_context_is_hidden() {
        for text in [
            "<system-reminder>be careful</system-reminder>",
            "# AGENTS.md instructions for /repo\n\n<INSTRUCTIONS>…",
            "<environment_context>cwd</environment_context>",
            "<local-command-caveat>Caveat</local-command-caveat>",
        ] {
            assert_eq!(classify(text), UserRecord::Hidden, "{text}");
        }
        assert_eq!(
            classify("<system-reminder>x</system-reminder>\nreal prompt"),
            prompt_of("real prompt")
        );
    }
}
