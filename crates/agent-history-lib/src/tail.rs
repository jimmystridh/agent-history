//! Following a Session's Transcript while its agent is still writing it.
//!
//! JSONL Sessions are read from the last complete line onwards, so a poll
//! costs only the new bytes. Parts keep their keys across polls, which lets
//! frontends update in place instead of rebuilding. A file that shrank or was
//! replaced (compaction, a mutation) is parsed again from the start.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::claude_parse::ClaudeParser;
use crate::codex_parse::CodexParser;
use crate::error::Result;
use crate::factory::apply_session_model;
use crate::session::SessionLocator;
use crate::transcript::Transcript;
use crate::unified::AgentHistory;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailChange {
    Unchanged,
    /// New Parts were added, or existing ones (a running Tool call) changed.
    Appended,
    /// The Transcript was read again from scratch.
    Reloaded,
}

pub struct TranscriptTail {
    locator: SessionLocator,
    transcript: Transcript,
    source: Source,
}

enum Source {
    Jsonl(JsonlFollower),
    /// Sessions that cannot be read incrementally (SQLite, missions,
    /// compressed archives): reloaded when their stamp changes.
    Reload(Option<Stamp>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stamp {
    File {
        len: u64,
        modified: Option<SystemTime>,
    },
    Updated(i64),
}

struct JsonlFollower {
    file: PathBuf,
    format: Format,
    parser: Parser,
    offset: u64,
    identity: Option<u64>,
}

#[derive(Clone, Copy)]
enum Format {
    Claude,
    Droid,
    Codex,
}

enum Parser {
    Claude(Box<ClaudeParser>),
    Codex(Box<CodexParser>),
}

impl AgentHistory {
    pub fn tail(&self, locator: &SessionLocator) -> Result<TranscriptTail> {
        let follower = match locator {
            SessionLocator::ClaudeFile { file, .. } => Some((file, Format::Claude)),
            SessionLocator::FactorySession { file, .. } => Some((file, Format::Droid)),
            SessionLocator::CodexFile { file, .. }
                if file.extension().is_some_and(|ext| ext == "jsonl") =>
            {
                Some((file, Format::Codex))
            }
            _ => None,
        };
        if let Some((file, format)) = follower {
            let mut follower = JsonlFollower::new(file.clone(), format);
            follower.read_new_lines()?;
            return Ok(TranscriptTail {
                locator: locator.clone(),
                transcript: follower.snapshot(),
                source: Source::Jsonl(follower),
            });
        }
        Ok(TranscriptTail {
            locator: locator.clone(),
            transcript: self.get_transcript_for(locator)?,
            source: Source::Reload(self.stamp(locator)),
        })
    }

    fn stamp(&self, locator: &SessionLocator) -> Option<Stamp> {
        match locator {
            SessionLocator::OpenCode { id, .. } => self
                .opencode_reader()
                .session_updated_at(id)
                .map(Stamp::Updated),
            SessionLocator::FactoryMission { file, .. } => {
                file_stamp(&file.join("progress_log.jsonl"))
            }
            SessionLocator::Antigravity { file, .. } => {
                let (len, modified) = crate::antigravity::content_stamp(file);
                Some(Stamp::File { len, modified })
            }
            other => file_stamp(other.file()),
        }
    }
}

impl TranscriptTail {
    pub fn transcript(&self) -> &Transcript {
        &self.transcript
    }

    pub fn locator(&self) -> &SessionLocator {
        &self.locator
    }

    pub fn poll(&mut self, history: &AgentHistory) -> Result<TailChange> {
        match &mut self.source {
            Source::Jsonl(follower) => {
                let change = follower.read_new_lines()?;
                if change != TailChange::Unchanged {
                    self.transcript = follower.snapshot();
                }
                Ok(change)
            }
            Source::Reload(stamp) => {
                let current = history.stamp(&self.locator);
                if current == *stamp {
                    return Ok(TailChange::Unchanged);
                }
                self.transcript = history.get_transcript_for(&self.locator)?;
                *stamp = current;
                Ok(TailChange::Reloaded)
            }
        }
    }
}

impl JsonlFollower {
    fn new(file: PathBuf, format: Format) -> Self {
        let parser = Self::fresh_parser(&file, format);
        Self {
            file,
            format,
            parser,
            offset: 0,
            identity: None,
        }
    }

    fn fresh_parser(file: &Path, format: Format) -> Parser {
        match format {
            Format::Claude | Format::Droid => Parser::Claude(Box::new(ClaudeParser::new(file))),
            Format::Codex => Parser::Codex(Box::new(CodexParser::new())),
        }
    }

    fn read_new_lines(&mut self) -> Result<TailChange> {
        let metadata = fs::metadata(&self.file)?;
        let identity = file_identity(&metadata);
        let mut change = TailChange::Unchanged;
        if metadata.len() < self.offset || (self.identity.is_some() && identity != self.identity) {
            self.parser = Self::fresh_parser(&self.file, self.format);
            self.offset = 0;
            change = TailChange::Reloaded;
        }
        self.identity = identity;
        if metadata.len() == self.offset {
            return Ok(change);
        }

        let mut file = File::open(&self.file)?;
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        // A line still being written is read on a later poll.
        let Some(last_newline) = bytes.iter().rposition(|byte| *byte == b'\n') else {
            return Ok(change);
        };
        for line in bytes[..last_newline].split(|byte| *byte == b'\n') {
            let line = String::from_utf8_lossy(line);
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() {
                continue;
            }
            match &mut self.parser {
                Parser::Claude(parser) => parser.feed(line),
                Parser::Codex(parser) => parser.feed(line),
            }
        }
        self.offset += last_newline as u64 + 1;
        Ok(match change {
            TailChange::Reloaded => TailChange::Reloaded,
            _ => TailChange::Appended,
        })
    }

    fn snapshot(&self) -> Transcript {
        let mut transcript = match &self.parser {
            Parser::Claude(parser) => parser.snapshot(),
            Parser::Codex(parser) => parser.snapshot(),
        };
        if matches!(self.format, Format::Droid) {
            apply_session_model(&self.file, &mut transcript);
        }
        transcript
    }
}

fn file_stamp(path: &Path) -> Option<Stamp> {
    let metadata = fs::metadata(path).ok()?;
    Some(Stamp::File {
        len: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

#[cfg(unix)]
fn file_identity(metadata: &fs::Metadata) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    Some(metadata.ino())
}

#[cfg(not(unix))]
fn file_identity(_metadata: &fs::Metadata) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::{Part, ToolStatus};
    use crate::unified::HistoryRoots;
    use std::io::Write;

    fn append(path: &Path, text: &str) {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("open");
        file.write_all(text.as_bytes()).expect("append");
    }

    fn part_keys(transcript: &Transcript) -> Vec<String> {
        transcript
            .turns
            .iter()
            .flat_map(|turn| turn.parts.iter().map(|part| part.key().to_string()))
            .collect()
    }

    #[test]
    fn appended_lines_extend_transcript_and_keep_existing_keys() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let history = AgentHistory::with_roots(HistoryRoots::under_home(temp.path()));
        let file = temp.path().join("s.jsonl");
        append(&file, "{\"type\":\"user\",\"uuid\":\"u1\",\"message\":{\"role\":\"user\",\"content\":\"run tests\"}}\n");
        append(&file, "{\"type\":\"assistant\",\"uuid\":\"a1\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Bash\",\"input\":{\"command\":\"cargo test\"}}]}}\n");
        let locator = SessionLocator::ClaudeFile {
            id: "s".into(),
            file: file.clone(),
        };
        let mut tail = history.tail(&locator).expect("tail");
        let before = part_keys(tail.transcript());
        let running = tail.transcript().tool_calls().next().expect("call").status;
        assert_eq!(running, ToolStatus::Running);

        assert_eq!(tail.poll(&history).expect("poll"), TailChange::Unchanged);
        // Half a line: not visible yet.
        append(&file, "{\"type\":\"user\",\"uuid\":\"u2\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",");
        assert_eq!(tail.poll(&history).expect("poll"), TailChange::Unchanged);
        append(&file, "\"tool_use_id\":\"t1\",\"content\":\"ok\"}]}}\n");
        assert_eq!(tail.poll(&history).expect("poll"), TailChange::Appended);

        let call = tail.transcript().tool_calls().next().expect("call");
        assert_eq!(
            call.status,
            ToolStatus::Succeeded,
            "running call resolved in place"
        );
        assert_eq!(part_keys(tail.transcript())[..before.len()], before[..]);
    }

    #[test]
    fn rewritten_file_reloads_from_start() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let history = AgentHistory::with_roots(HistoryRoots::under_home(temp.path()));
        let file = temp.path().join("s.jsonl");
        append(&file, "{\"type\":\"user\",\"uuid\":\"u1\",\"message\":{\"role\":\"user\",\"content\":\"first version of a long prompt\"}}\n");
        let locator = SessionLocator::ClaudeFile {
            id: "s".into(),
            file: file.clone(),
        };
        let mut tail = history.tail(&locator).expect("tail");
        fs::write(&file, "{\"type\":\"user\",\"uuid\":\"u9\",\"message\":{\"role\":\"user\",\"content\":\"short\"}}\n")
            .expect("rewrite");
        assert_eq!(tail.poll(&history).expect("poll"), TailChange::Reloaded);
        let Part::Text { text, .. } = &tail.transcript().turns[0].parts[0] else {
            panic!("text part");
        };
        assert_eq!(text, "short");
    }
}
