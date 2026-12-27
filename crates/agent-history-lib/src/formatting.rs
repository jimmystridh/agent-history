use std::io::BufRead;

/// Lines of a JSONL stream, replacing invalid UTF-8 instead of failing: one
/// corrupt byte must not hide a whole Session. Ends at a read error.
pub(crate) fn lossy_lines<R: BufRead>(reader: R) -> impl Iterator<Item = String> {
    try_lossy_lines(reader).map_while(std::io::Result::ok)
}

/// `lossy_lines` for callers that must not take a read error for the end of
/// the file.
pub(crate) fn try_lossy_lines<R: BufRead>(
    mut reader: R,
) -> impl Iterator<Item = std::io::Result<String>> {
    let mut buf = Vec::new();
    std::iter::from_fn(move || {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => None,
            Err(error) => Some(Err(error)),
            Ok(_) => {
                while buf.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
                    buf.pop();
                }
                Some(Ok(String::from_utf8_lossy(&buf).into_owned()))
            }
        }
    })
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lossy_lines_survive_invalid_utf8() {
        let data: &[u8] = b"{\"a\":1}\r\n\xff\xfe\n{\"b\":2}";
        let lines: Vec<String> = lossy_lines(data).collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "{\"a\":1}");
        assert_eq!(lines[2], "{\"b\":2}");
    }
}
