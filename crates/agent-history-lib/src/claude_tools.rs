use serde_json::Value;
use similar::TextDiff;

use crate::reader::Message;

pub(crate) fn tool_use_result_message(result: &serde_json::Map<String, Value>) -> Option<Message> {
    let mut body = String::new();
    push_output_block(
        &mut body,
        "Stdout",
        result.get("stdout").and_then(|x| x.as_str()),
    );
    push_output_block(
        &mut body,
        "Stderr",
        result.get("stderr").and_then(|x| x.as_str()),
    );

    if body.trim().is_empty() {
        return None;
    }

    let mut content = String::from("◀ Tool Result\n\n");
    content.push_str(&body);
    Some(Message {
        role: "tool".into(),
        content,
        model: None,
    })
}

pub(crate) fn tool_use_message(tool_use: &serde_json::Map<String, Value>) -> Option<Message> {
    let name = tool_use
        .get("name")
        .and_then(|x| x.as_str())
        .unwrap_or("tool");
    let content = match tool_use.get("input").and_then(|x| x.as_object()) {
        Some(input) if name.eq_ignore_ascii_case("edit") => edit_tool_content(input),
        Some(input) => generic_tool_content(name, input),
        None => format!("▶ Tool: {}\n", name),
    };

    if content.trim().is_empty() {
        return None;
    }

    Some(Message {
        role: "assistant".into(),
        content,
        model: None,
    })
}

fn push_output_block(body: &mut String, label: &str, output: Option<&str>) {
    let Some(output) = output else {
        return;
    };
    if output.trim().is_empty() {
        return;
    }

    body.push_str(label);
    body.push_str(":\n\n```\n");
    body.push_str(output);
    body.push_str("\n```\n");
}

fn edit_tool_content(input: &serde_json::Map<String, Value>) -> String {
    let file_path = input
        .get("file_path")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let old_s = input
        .get("old_string")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let new_s = input
        .get("new_string")
        .and_then(|x| x.as_str())
        .unwrap_or("");

    let mut pretty = format!("▶ Edit: {}\n\n", file_path);
    if old_s.is_empty() && new_s.is_empty() {
        return pretty;
    }

    let diff = TextDiff::from_lines(old_s, new_s);
    pretty.push_str("```diff\n");
    pretty.push_str("--- old\n");
    pretty.push_str("+++ new\n");
    for change in diff.iter_all_changes() {
        let sign = match change.tag() {
            similar::ChangeTag::Delete => '-',
            similar::ChangeTag::Insert => '+',
            similar::ChangeTag::Equal => ' ',
        };
        pretty.push(sign);
        pretty.push_str(change.value());
    }
    pretty.push_str("\n```\n");
    pretty
}

fn generic_tool_content(name: &str, input: &serde_json::Map<String, Value>) -> String {
    let mut pretty = format!("▶ Tool: {}\n\n", name);
    if let Some(cmd) = input.get("command").and_then(|x| x.as_str()) {
        pretty.push_str("Command:\n");
        pretty.push_str("```bash\n");
        pretty.push_str(cmd);
        pretty.push_str("\n```\n");
    }
    if let Some(desc) = input.get("description").and_then(|x| x.as_str()) {
        pretty.push_str(&format!("Description: {}\n", desc));
    }
    for (key, value) in input {
        if key == "command" || key == "description" {
            continue;
        }
        pretty.push_str(&format!("{}: {}\n", key, value));
    }
    pretty
}
