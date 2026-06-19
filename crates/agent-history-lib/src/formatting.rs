pub(crate) fn parse_rfc3339_ms(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

pub(crate) fn normalize_role(role: &str) -> String {
    let role = role.to_lowercase();
    if role.contains("user") {
        "user".into()
    } else if role.contains("assistant")
        || role.contains("claude")
        || role.contains("agent")
        || role.contains("ai")
    {
        "assistant".into()
    } else {
        role
    }
}

pub(crate) fn single_line(s: &str, max_chars: usize) -> String {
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
