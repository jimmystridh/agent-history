//! Antigravity's per-conversation annotations: `<app>/annotations/<id>.pbtxt`,
//! a `ConversationAnnotations` message in protobuf text format holding what
//! the user set on a conversation (title, archived, starred, …).
//!
//! Only `title`, `archived` and `archival_status_timestamp` are ever
//! rewritten. Every other field is kept byte for byte, and text this parser does not fully
//! understand is refused rather than guessed at.

use std::ops::Range;

use crate::error::{HistoryError, Result};

const ARCHIVED: &str = "archived";
const ARCHIVED_AT: &str = "archival_status_timestamp";
const TITLE: &str = "title";

/// One annotations file, parsed down to its top-level fields.
#[derive(Debug, Clone, Default)]
pub struct Annotations {
    text: String,
    fields: Vec<Field>,
}

#[derive(Debug, Clone)]
struct Field {
    name: String,
    /// From the name up to the next field, separator and spacing included.
    span: Range<usize>,
    value: Value,
}

#[derive(Debug, Clone)]
enum Value {
    Scalar(String),
    Text(String),
    Composite,
}

impl Annotations {
    pub fn parse(text: &str) -> Result<Self> {
        let fields = Parser::new(text)
            .top_level()
            .map_err(|reason| HistoryError::UnrecognisedStorage("Antigravity", reason))?;
        Ok(Self {
            text: text.to_string(),
            fields,
        })
    }

    pub fn is_archived(&self) -> bool {
        self.fields
            .iter()
            .rev()
            .find(|field| field.name == ARCHIVED)
            .is_some_and(|field| {
                matches!(&field.value, Value::Scalar(raw) if matches!(raw.as_str(), "true" | "True" | "t" | "1"))
            })
    }

    pub fn title(&self) -> Option<&str> {
        self.fields
            .iter()
            .rev()
            .find_map(|field| match (&field.value, field.name == TITLE) {
                (Value::Text(title), true) => Some(title.as_str()),
                _ => None,
            })
            .filter(|title| !title.trim().is_empty())
    }

    /// The text with `archived` set to `archived` and stamped with `at_ms`,
    /// every other field left as it was.
    pub fn with_archived(&self, archived: bool, at_ms: i64) -> String {
        self.replacing(
            &[ARCHIVED, ARCHIVED_AT],
            Some(format!(
                "{ARCHIVED}:{archived} {ARCHIVED_AT}:{{seconds:{} nanos:{}}}",
                at_ms.div_euclid(1000),
                at_ms.rem_euclid(1000) * 1_000_000
            )),
        )
    }

    /// The text with `title` set to `title`, or removed when it is blank,
    /// every other field left as it was.
    pub fn with_title(&self, title: &str) -> String {
        let title = title.trim();
        self.replacing(
            &[TITLE],
            (!title.is_empty()).then(|| format!("{TITLE}:{}", quoted(title))),
        )
    }

    fn replacing(&self, names: &[&str], appended: Option<String>) -> String {
        let mut kept = String::with_capacity(self.text.len() + 64);
        let mut from = 0;
        for field in self
            .fields
            .iter()
            .filter(|field| names.contains(&field.name.as_str()))
        {
            kept.push_str(&self.text[from..field.span.start]);
            from = field.span.end;
        }
        kept.push_str(&self.text[from..]);
        let mut out = kept.trim_end().to_string();
        if let Some(appended) = appended {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&appended);
        }
        if self.text.ends_with('\n') && !out.is_empty() {
            out.push('\n');
        }
        out
    }
}

fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ if character.is_control() => {
                for byte in character.to_string().bytes() {
                    out.push_str(&format!("\\{byte:03o}"));
                }
            }
            _ => out.push(character),
        }
    }
    out.push('"');
    out
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    at: usize,
}

type Parsed<T> = std::result::Result<T, String>;

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            bytes: text.as_bytes(),
            at: 0,
        }
    }

    fn top_level(mut self) -> Parsed<Vec<Field>> {
        let mut fields = Vec::new();
        self.skip_space();
        while self.at < self.bytes.len() {
            let start = self.at;
            let (name, value) = self.field()?;
            self.skip_separator();
            fields.push(Field {
                name,
                span: start..self.at,
                value,
            });
        }
        Ok(fields)
    }

    fn message_body(&mut self, close: u8) -> Parsed<()> {
        loop {
            self.skip_space();
            match self.peek() {
                Some(byte) if byte == close => {
                    self.at += 1;
                    return Ok(());
                }
                Some(_) => {
                    self.field()?;
                    self.skip_separator();
                }
                None => return Err(self.error("unclosed message")),
            }
        }
    }

    fn field(&mut self) -> Parsed<(String, Value)> {
        let name = self.identifier()?;
        self.skip_space();
        let colon = self.peek() == Some(b':');
        if colon {
            self.at += 1;
            self.skip_space();
        }
        let value = match self.peek() {
            Some(b'{' | b'<') => self.composite()?,
            Some(b'[') => self.list()?,
            _ if colon => self.scalar()?,
            _ => return Err(self.error("expected `:` after a field name")),
        };
        Ok((name, value))
    }

    fn composite(&mut self) -> Parsed<Value> {
        let close = if self.bytes[self.at] == b'{' {
            b'}'
        } else {
            b'>'
        };
        self.at += 1;
        self.message_body(close)?;
        Ok(Value::Composite)
    }

    fn list(&mut self) -> Parsed<Value> {
        self.at += 1;
        loop {
            self.skip_space();
            match self.peek() {
                Some(b']') => {
                    self.at += 1;
                    return Ok(Value::Composite);
                }
                Some(b'{' | b'<') => {
                    self.composite()?;
                }
                Some(_) => {
                    self.scalar()?;
                }
                None => return Err(self.error("unclosed list")),
            }
            self.skip_space();
            if self.peek() == Some(b',') {
                self.at += 1;
            }
        }
    }

    fn scalar(&mut self) -> Parsed<Value> {
        match self.peek() {
            Some(b'"' | b'\'') => {
                let mut text = Vec::new();
                while matches!(self.peek(), Some(b'"' | b'\'')) {
                    text.extend(self.string()?);
                    self.skip_space();
                }
                Ok(Value::Text(String::from_utf8_lossy(&text).into_owned()))
            }
            Some(byte) if byte == b'-' || byte == b'+' || byte == b'.' || is_word(byte) => {
                let start = self.at;
                self.at += 1;
                while self.peek().is_some_and(|byte| {
                    is_word(byte) || byte == b'.' || byte == b'+' || byte == b'-'
                }) {
                    self.at += 1;
                }
                Ok(Value::Scalar(self.text[start..self.at].to_string()))
            }
            _ => Err(self.error("expected a value")),
        }
    }

    fn string(&mut self) -> Parsed<Vec<u8>> {
        let quote = self.bytes[self.at];
        self.at += 1;
        let mut out = Vec::new();
        loop {
            let byte = self.next().ok_or_else(|| self.error("unclosed string"))?;
            match byte {
                _ if byte == quote => return Ok(out),
                b'\n' => return Err(self.error("line break in a string")),
                b'\\' => self.escape(&mut out)?,
                _ => out.push(byte),
            }
        }
    }

    fn escape(&mut self, out: &mut Vec<u8>) -> Parsed<()> {
        let byte = self.next().ok_or_else(|| self.error("unclosed string"))?;
        let simple = match byte {
            b'n' => Some(b'\n'),
            b't' => Some(b'\t'),
            b'r' => Some(b'\r'),
            b'a' => Some(0x07),
            b'b' => Some(0x08),
            b'f' => Some(0x0c),
            b'v' => Some(0x0b),
            b'?' => Some(b'?'),
            b'\\' | b'\'' | b'"' => Some(byte),
            _ => None,
        };
        if let Some(simple) = simple {
            out.push(simple);
            return Ok(());
        }
        match byte {
            b'0'..=b'7' => {
                let mut value = u32::from(byte - b'0');
                for _ in 0..2 {
                    match self.peek() {
                        Some(digit @ b'0'..=b'7') => {
                            value = value * 8 + u32::from(digit - b'0');
                            self.at += 1;
                        }
                        _ => break,
                    }
                }
                out.push(u8::try_from(value).map_err(|_| self.error("octal escape out of range"))?);
            }
            b'x' => out.push(self.hex(2)? as u8),
            b'u' | b'U' => {
                let digits = if byte == b'u' { 4 } else { 8 };
                let code = char::from_u32(self.hex(digits)?)
                    .ok_or_else(|| self.error("invalid unicode escape"))?;
                out.extend(code.to_string().as_bytes());
            }
            _ => return Err(self.error("unknown string escape")),
        }
        Ok(())
    }

    fn hex(&mut self, digits: usize) -> Parsed<u32> {
        let end = self.at + digits;
        let text = self
            .text
            .get(self.at..end)
            .filter(|text| text.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or_else(|| self.error("invalid hex escape"))?;
        self.at = end;
        u32::from_str_radix(text, 16).map_err(|_| self.error("invalid hex escape"))
    }

    fn identifier(&mut self) -> Parsed<String> {
        let start = self.at;
        while self.peek().is_some_and(is_word) {
            self.at += 1;
        }
        if start == self.at || self.bytes[start].is_ascii_digit() {
            return Err(self.error("expected a field name"));
        }
        Ok(self.text[start..self.at].to_string())
    }

    fn skip_separator(&mut self) {
        self.skip_space();
        if matches!(self.peek(), Some(b',' | b';')) {
            self.at += 1;
            self.skip_space();
        }
    }

    fn skip_space(&mut self) {
        while let Some(byte) = self.peek() {
            match byte {
                b'#' => {
                    while self.peek().is_some_and(|byte| byte != b'\n') {
                        self.at += 1;
                    }
                }
                _ if byte.is_ascii_whitespace() => self.at += 1,
                _ => return,
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.at += 1;
        Some(byte)
    }

    fn error(&self, reason: &str) -> String {
        format!("annotation text: {reason} at byte {}", self.at)
    }
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT_MS: i64 = 1_796_000_000_123;
    const STAMP: &str = "archival_status_timestamp:{seconds:1796000000 nanos:123000000}";

    #[test]
    fn reads_titles_and_the_archived_flag() {
        let plain = Annotations::parse(r#"title:"Review Shell Script Code""#).unwrap();
        assert_eq!(plain.title(), Some("Review Shell Script Code"));
        assert!(!plain.is_archived());

        let archived = Annotations::parse(
            "last_user_view_time:{seconds:1779499173 nanos:374000000}  archived: true",
        )
        .unwrap();
        assert!(archived.is_archived());
        assert_eq!(archived.title(), None);
    }

    #[test]
    fn decodes_escaped_and_multilingual_titles() {
        let annotations =
            Annotations::parse(r#"title:"Fr\303\245ga om \"tak\" år" tags:["a", "b"]"#).unwrap();
        assert_eq!(annotations.title(), Some("Fråga om \"tak\" år"));
    }

    #[test]
    fn renaming_replaces_the_title_and_keeps_every_other_field() {
        let original = "title:\"Old\"  last_user_view_time:{seconds:1 nanos:2}\n";
        let renamed = Annotations::parse(original)
            .unwrap()
            .with_title("  Fråga om \"tak\"\\ny\nrad\u{1}  ");
        assert_eq!(
            renamed,
            "last_user_view_time:{seconds:1 nanos:2} title:\"Fråga om \\\"tak\\\"\\\\ny\\nrad\\001\"\n"
        );
        let reread = Annotations::parse(&renamed).unwrap();
        assert_eq!(reread.title(), Some("Fråga om \"tak\"\\ny\nrad\u{1}"));

        let fresh = Annotations::default().with_title("New");
        assert_eq!(fresh, r#"title:"New""#);
    }

    #[test]
    fn a_blank_title_removes_it() {
        let annotations = Annotations::parse(r#"title:"Old" archived:true"#).unwrap();
        assert_eq!(annotations.with_title("   "), "archived:true");
        assert_eq!(
            Annotations::parse(r#"title:"Old""#).unwrap().with_title(""),
            ""
        );
    }

    #[test]
    fn archiving_keeps_every_other_field_byte_for_byte() {
        let original =
            r#"title:"Swedish Politics"  last_user_view_time:{seconds:1 nanos:2} starred:true"#;
        let archived = Annotations::parse(original)
            .unwrap()
            .with_archived(true, AT_MS);
        assert_eq!(archived, format!("{original} archived:true {STAMP}"));

        let restored = Annotations::parse(&archived)
            .unwrap()
            .with_archived(false, AT_MS);
        assert_eq!(restored, format!("{original} archived:false {STAMP}"));
        assert!(!Annotations::parse(&restored).unwrap().is_archived());
    }

    #[test]
    fn replaces_an_archived_flag_in_the_middle() {
        let original = r#"title:"x" archived:false last_user_view_time:{seconds:1}"#;
        let archived = Annotations::parse(original)
            .unwrap()
            .with_archived(true, AT_MS);
        assert_eq!(
            archived,
            format!(r#"title:"x" last_user_view_time:{{seconds:1}} archived:true {STAMP}"#)
        );
    }

    #[test]
    fn a_missing_file_becomes_just_the_flag() {
        let archived = Annotations::default().with_archived(true, AT_MS);
        assert_eq!(archived, format!("archived:true {STAMP}"));
        assert!(Annotations::parse(&archived).unwrap().is_archived());
    }

    #[test]
    fn refuses_text_it_does_not_understand() {
        for text in [
            r#"[ext.field]:1"#,
            r#"title:"unclosed"#,
            r#"title "no colon""#,
            r#"cli_settings:{mode:1"#,
            r#"title:"bad \q escape""#,
        ] {
            assert!(Annotations::parse(text).is_err(), "should refuse {text}");
        }
    }

    #[test]
    #[ignore = "reads the real ~/.gemini annotations"]
    fn parses_every_real_annotation_file() {
        let home = dirs::home_dir().unwrap().join(".gemini");
        let mut count = 0;
        for app in ["antigravity-cli", "antigravity", "antigravity-ide"] {
            let Ok(entries) = std::fs::read_dir(home.join(app).join("annotations")) else {
                continue;
            };
            for path in entries.flatten().map(|entry| entry.path()) {
                let text = std::fs::read_to_string(&path).unwrap();
                let annotations = Annotations::parse(&text)
                    .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
                let rewritten =
                    Annotations::parse(&annotations.with_archived(true, AT_MS)).unwrap();
                assert!(rewritten.is_archived(), "{}", path.display());
                assert_eq!(rewritten.title(), annotations.title(), "{}", path.display());
                let renamed = Annotations::parse(&annotations.with_title("Fråga \"x\"")).unwrap();
                assert_eq!(renamed.title(), Some("Fråga \"x\""), "{}", path.display());
                assert_eq!(renamed.is_archived(), annotations.is_archived());
                count += 1;
            }
        }
        println!("parsed {count} annotation files");
    }
}
