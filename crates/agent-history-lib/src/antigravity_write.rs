//! Renames, archives and restores Antigravity conversations the way
//! Antigravity does: through each conversation's annotations file. A title
//! belongs to one conversation; archiving moves the conversation and all its
//! sub-agent conversations together.

use chrono::Utc;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use crate::antigravity::{annotation_file, AntigravityReader};
use crate::antigravity_annotations::Annotations;
use crate::error::{HistoryError, Result};
use crate::operations::MutationOutcome;

const APP: &str = "Antigravity";

/// How long Antigravity gets to write a cached copy over ours before the
/// change is checked.
const SETTLE: Duration = Duration::from_millis(250);

pub struct AntigravityWriter {
    reader: AntigravityReader,
    backup_root: PathBuf,
}

/// One annotations file about to change.
struct Change {
    path: PathBuf,
    original: Option<String>,
    updated: String,
}

impl AntigravityWriter {
    pub fn new(home: PathBuf, backup_root: PathBuf) -> Self {
        Self {
            reader: AntigravityReader::with_home(home),
            backup_root,
        }
    }

    /// Whether Antigravity may still be working on the conversation or one
    /// of its sub-agent conversations.
    pub fn is_running(&self, id: &str) -> Result<bool> {
        Ok(self
            .reader
            .family(id)?
            .iter()
            .any(|(member, file)| self.reader.is_running(member, file)))
    }

    pub fn archive(&self, id: &str) -> Result<MutationOutcome> {
        self.set_archived(id, true)
    }

    pub fn unarchive(&self, id: &str) -> Result<MutationOutcome> {
        self.set_archived(id, false)
    }

    pub fn rename(&self, id: &str, title: &str) -> Result<MutationOutcome> {
        let conversation = self
            .reader
            .family(id)?
            .into_iter()
            .next()
            .expect("the family starts with the conversation");
        let title = title.trim();
        self.apply(
            vec![conversation],
            |annotations| annotations.with_title(title),
            |annotations| annotations.title().unwrap_or_default() == title,
        )
    }

    fn set_archived(&self, id: &str, archived: bool) -> Result<MutationOutcome> {
        let now_ms = Utc::now().timestamp_millis();
        self.apply(
            self.reader.family(id)?,
            |annotations| annotations.with_archived(archived, now_ms),
            |annotations| annotations.is_archived() == archived,
        )
    }

    /// Rewrites the annotations of every conversation in `members` with
    /// `edit`, all or none, and checks with `landed` that Antigravity did
    /// not write its own copy over the change.
    fn apply(
        &self,
        members: Vec<(String, PathBuf)>,
        edit: impl Fn(&Annotations) -> String,
        landed: impl Fn(&Annotations) -> bool,
    ) -> Result<MutationOutcome> {
        if members
            .iter()
            .any(|(member, file)| self.reader.is_running(member, file))
        {
            return Err(HistoryError::SessionRunning(APP));
        }
        let changes = members
            .iter()
            .map(|(member, file)| plan(member, file, &edit))
            .collect::<Result<Vec<_>>>()?;
        for ((member, _), change) in members.iter().zip(&changes) {
            if let Some(original) = &change.original {
                self.backup(member, original)?;
            }
        }
        let mut written = Vec::new();
        for change in &changes {
            if let Err(error) = write_atomically(&change.path, &change.updated) {
                restore(&written);
                return Err(error);
            }
            written.push(change);
        }
        thread::sleep(SETTLE);
        let overwritten = changes.iter().any(|change| {
            fs::read_to_string(&change.path)
                .ok()
                .and_then(|text| Annotations::parse(&text).ok())
                .is_none_or(|now| !landed(&now))
        });
        if overwritten {
            let ours: Vec<&Change> = changes
                .iter()
                .filter(|change| {
                    fs::read_to_string(&change.path).ok().as_ref() == Some(&change.updated)
                })
                .collect();
            restore(&ours);
            return Err(HistoryError::OverwrittenBy(APP));
        }
        let (id, file) = members
            .into_iter()
            .next()
            .expect("there is at least the conversation itself");
        Ok(MutationOutcome { id, file })
    }

    fn backup(&self, id: &str, original: &str) -> Result<()> {
        let dir = self.backup_root.join("antigravity").join(id);
        fs::create_dir_all(&dir)?;
        let name = format!("{}.pbtxt", Utc::now().format("%Y%m%dT%H%M%S%.3fZ"));
        fs::write(dir.join(name), original)?;
        Ok(())
    }
}

fn plan(id: &str, file: &Path, edit: impl Fn(&Annotations) -> String) -> Result<Change> {
    let path =
        annotation_file(file, id).ok_or_else(|| HistoryError::InvalidPath(file.to_path_buf()))?;
    let original = match fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let annotations = match &original {
        Some(text) => Annotations::parse(text)?,
        None => Annotations::default(),
    };
    Ok(Change {
        updated: edit(&annotations),
        path,
        original,
    })
}

fn write_atomically(path: &Path, text: &str) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| HistoryError::InvalidPath(path.to_path_buf()))?;
    fs::create_dir_all(dir)?;
    let mut temp = path.as_os_str().to_owned();
    temp.push(".agent-history.tmp");
    let temp = PathBuf::from(temp);
    fs::write(&temp, text)?;
    fs::rename(&temp, path).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })?;
    Ok(())
}

fn restore(changes: &[&Change]) {
    for change in changes {
        let _ = match &change.original {
            Some(original) => write_atomically(&change.path, original),
            None => fs::remove_file(&change.path).map_err(Into::into),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::antigravity::{conversation, Conversation, CHILD_ID, PARENT_ID};
    use std::fs::File;
    use std::time::SystemTime;

    struct Home {
        _dir: tempfile::TempDir,
        gemini: PathBuf,
        backups: PathBuf,
    }

    fn family_home() -> Home {
        let dir = tempfile::tempdir().unwrap();
        conversation(dir.path(), Conversation::parent()).unwrap();
        conversation(dir.path(), Conversation::child(PARENT_ID)).unwrap();
        let gemini = dir.path().join(".gemini");
        Home {
            backups: dir.path().join("data").join("backups"),
            gemini,
            _dir: dir,
        }
    }

    fn conversation_file(gemini: &Path, id: &str) -> PathBuf {
        gemini
            .join("antigravity-cli")
            .join("conversations")
            .join(format!("{id}.db"))
    }

    fn annotations_of(gemini: &Path, id: &str) -> PathBuf {
        gemini
            .join("antigravity-cli")
            .join("annotations")
            .join(format!("{id}.pbtxt"))
    }

    fn writer(home: &Home) -> AntigravityWriter {
        AntigravityWriter::new(home.gemini.clone(), home.backups.clone())
    }

    fn listed(home: &Home, archived: bool) -> Vec<String> {
        let reader = AntigravityReader::with_home(home.gemini.clone());
        let list = if archived {
            reader.list_archived()
        } else {
            reader.list_sessions()
        };
        list.unwrap().into_iter().map(|meta| meta.id).collect()
    }

    #[test]
    fn archiving_moves_the_whole_family_and_restoring_brings_it_back() {
        let home = family_home();
        fs::create_dir_all(annotations_of(&home.gemini, PARENT_ID).parent().unwrap()).unwrap();
        let original = r#"title:"Retry fix, renamed"  last_user_view_time:{seconds:1 nanos:2}"#;
        fs::write(annotations_of(&home.gemini, PARENT_ID), original).unwrap();

        let outcome = writer(&home).archive(PARENT_ID).unwrap();
        assert_eq!(outcome.id, PARENT_ID);
        assert_eq!(listed(&home, false), Vec::<String>::new());
        assert_eq!(listed(&home, true), [PARENT_ID]);
        let parent = fs::read_to_string(annotations_of(&home.gemini, PARENT_ID)).unwrap();
        assert!(parent.starts_with(&format!(
            "{original} archived:true archival_status_timestamp:{{"
        )));
        let child = fs::read_to_string(annotations_of(&home.gemini, CHILD_ID)).unwrap();
        assert!(
            child.starts_with("archived:true "),
            "the child goes along: {child}"
        );
        let backups = fs::read_dir(home.backups.join("antigravity").join(PARENT_ID)).unwrap();
        assert_eq!(
            fs::read_to_string(backups.flatten().next().unwrap().path()).unwrap(),
            original
        );

        writer(&home).unarchive(PARENT_ID).unwrap();
        assert_eq!(listed(&home, false), [PARENT_ID]);
        assert_eq!(listed(&home, true), Vec::<String>::new());
        let archived = AntigravityReader::with_home(home.gemini.clone())
            .list_sessions()
            .unwrap();
        assert_eq!(
            archived[0].custom_title.as_deref(),
            Some("Retry fix, renamed")
        );
    }

    #[test]
    fn renaming_titles_only_the_conversation_and_keeps_its_other_fields() {
        let home = family_home();
        let parent = annotations_of(&home.gemini, PARENT_ID);
        fs::create_dir_all(parent.parent().unwrap()).unwrap();
        let original = "title:\"Old\" last_user_view_time:{seconds:1 nanos:2} archived:false";
        fs::write(&parent, original).unwrap();

        let outcome = writer(&home).rename(PARENT_ID, "  Ny titel  ").unwrap();
        assert_eq!(outcome.id, PARENT_ID);
        assert_eq!(
            fs::read_to_string(&parent).unwrap(),
            r#"last_user_view_time:{seconds:1 nanos:2} archived:false title:"Ny titel""#
        );
        assert!(
            !annotations_of(&home.gemini, CHILD_ID).exists(),
            "sub-agent conversations keep their own titles"
        );
        let listed = AntigravityReader::with_home(home.gemini.clone())
            .list_sessions()
            .unwrap();
        assert_eq!(listed[0].custom_title.as_deref(), Some("Ny titel"));
        let backups = fs::read_dir(home.backups.join("antigravity").join(PARENT_ID)).unwrap();
        assert_eq!(
            fs::read_to_string(backups.flatten().next().unwrap().path()).unwrap(),
            original
        );

        writer(&home).rename(PARENT_ID, "").unwrap();
        assert_eq!(
            fs::read_to_string(&parent).unwrap(),
            "last_user_view_time:{seconds:1 nanos:2} archived:false"
        );
    }

    #[test]
    fn renaming_a_conversation_without_annotations_creates_them() {
        let home = family_home();
        writer(&home).rename(CHILD_ID, "Sub-agent").unwrap();
        assert_eq!(
            fs::read_to_string(annotations_of(&home.gemini, CHILD_ID)).unwrap(),
            r#"title:"Sub-agent""#
        );
    }

    #[test]
    fn refuses_to_rename_a_running_conversation() {
        let home = family_home();
        File::options()
            .write(true)
            .open(conversation_file(&home.gemini, PARENT_ID))
            .unwrap()
            .set_modified(SystemTime::now())
            .unwrap();

        assert!(matches!(
            writer(&home).rename(PARENT_ID, "New"),
            Err(HistoryError::SessionRunning(APP))
        ));
        assert!(!annotations_of(&home.gemini, PARENT_ID).exists());
    }

    #[test]
    fn refuses_while_a_member_of_the_family_is_running() {
        let home = family_home();
        File::options()
            .write(true)
            .open(conversation_file(&home.gemini, CHILD_ID))
            .unwrap()
            .set_modified(SystemTime::now())
            .unwrap();

        assert!(writer(&home).is_running(PARENT_ID).unwrap());
        assert!(matches!(
            writer(&home).archive(PARENT_ID),
            Err(HistoryError::SessionRunning(APP))
        ));
        assert!(
            !annotations_of(&home.gemini, PARENT_ID).exists(),
            "nothing written"
        );
    }

    #[test]
    fn refuses_annotations_it_does_not_understand_and_writes_nothing() {
        let home = family_home();
        let child = annotations_of(&home.gemini, CHILD_ID);
        fs::create_dir_all(child.parent().unwrap()).unwrap();
        fs::write(&child, "[ext.unknown]:{x:1}").unwrap();

        assert!(matches!(
            writer(&home).archive(PARENT_ID),
            Err(HistoryError::UnrecognisedStorage(APP, _))
        ));
        assert!(!annotations_of(&home.gemini, PARENT_ID).exists());
        assert_eq!(fs::read_to_string(&child).unwrap(), "[ext.unknown]:{x:1}");
    }

    #[test]
    fn notices_antigravity_writing_its_own_copy_over_the_change() {
        let home = family_home();
        let parent = annotations_of(&home.gemini, PARENT_ID);
        fs::create_dir_all(parent.parent().unwrap()).unwrap();
        fs::write(&parent, r#"title:"cached""#).unwrap();
        let cached = parent.clone();
        let antigravity = thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while std::time::Instant::now() < deadline {
                if fs::read_to_string(&cached).is_ok_and(|text| text.contains("archived:true")) {
                    fs::write(&cached, r#"title:"cached""#).unwrap();
                    return;
                }
                thread::sleep(Duration::from_millis(5));
            }
        });

        let result = writer(&home).archive(PARENT_ID);
        antigravity.join().unwrap();
        assert!(
            matches!(result, Err(HistoryError::OverwrittenBy(APP))),
            "{result:?}"
        );
        assert!(
            !annotations_of(&home.gemini, CHILD_ID).exists(),
            "the rest of the family is put back"
        );
        assert_eq!(listed(&home, false), [PARENT_ID]);
    }
}
