use serde_json::Value;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use crate::error::{HistoryError, Result};
use crate::paths::{archive_root_dir, compute_relative_path, encode_path_to_dir_name};
use crate::replace::write_like;

/// Result of a session action, containing the paths involved.
#[derive(Debug, Clone)]
pub struct SessionAction {
    pub original_path: PathBuf,
    pub new_path: PathBuf,
}

/// Generate a new UUID v4 string.
pub fn generate_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Archive a session file by moving it to the archive directory.
/// The archive maintains the same relative directory structure as the projects directory.
pub fn archive_session(file: &Path, projects_dir: &Path) -> Result<SessionAction> {
    if !file.exists() {
        return Err(HistoryError::SessionNotFound(file.to_path_buf()));
    }

    let relative_path = compute_relative_path(file, projects_dir)?;
    let archive_root = archive_root_dir(projects_dir);
    let archived_path = archive_root.join(&relative_path);

    if archived_path.exists() {
        return Err(HistoryError::DestinationExists(archived_path));
    }

    if let Some(parent) = archived_path.parent() {
        fs::create_dir_all(parent)?;
    }

    fs::rename(file, &archived_path)?;

    Ok(SessionAction {
        original_path: file.to_path_buf(),
        new_path: archived_path,
    })
}

/// Restore an archived session back to the projects directory.
pub fn unarchive_session(
    archived_file: &Path,
    archive_dir: &Path,
    projects_dir: &Path,
) -> Result<SessionAction> {
    if !archived_file.exists() {
        return Err(HistoryError::SessionNotFound(archived_file.to_path_buf()));
    }

    let relative_path = compute_relative_path(archived_file, archive_dir)?;
    let restored_path = projects_dir.join(&relative_path);

    if restored_path.exists() {
        return Err(HistoryError::DestinationExists(restored_path));
    }

    if let Some(parent) = restored_path.parent() {
        fs::create_dir_all(parent)?;
    }

    fs::rename(archived_file, &restored_path)?;

    Ok(SessionAction {
        original_path: archived_file.to_path_buf(),
        new_path: restored_path,
    })
}

/// Rename a session by updating its summary line.
/// This prepends a new summary line and removes any existing summary lines.
pub fn rename_session(file: &Path, new_summary: &str) -> Result<SessionAction> {
    if !file.exists() {
        return Err(HistoryError::SessionNotFound(file.to_path_buf()));
    }

    let summary = serde_json::json!({
        "type": "summary",
        "summary": new_summary
    });
    rewrite_session(file, file, &summary, |line| has_type(line, "summary"))?;

    Ok(SessionAction {
        original_path: file.to_path_buf(),
        new_path: file.to_path_buf(),
    })
}

/// Move a session to a different project directory (change its cwd).
/// This updates the metadata in the file and moves it to the appropriate directory.
pub fn repath_session(file: &Path, new_cwd: &str, projects_dir: &Path) -> Result<SessionAction> {
    if !file.exists() {
        return Err(HistoryError::SessionNotFound(file.to_path_buf()));
    }

    let new_cwd = new_cwd.trim();
    if new_cwd.is_empty() {
        return Err(HistoryError::EmptyPath);
    }

    let file_name = file
        .file_name()
        .ok_or_else(|| HistoryError::InvalidPath(file.to_path_buf()))?;

    let new_dir = projects_dir.join(encode_path_to_dir_name(new_cwd));
    fs::create_dir_all(&new_dir)?;
    let new_path = new_dir.join(file_name);
    let moves = new_path != file;
    if moves && new_path.exists() {
        return Err(HistoryError::DestinationExists(new_path));
    }

    let metadata = serde_json::json!({
        "type": "metadata",
        "cwd": new_cwd
    });
    rewrite_session(file, &new_path, &metadata, only_records_path)?;
    if moves {
        fs::remove_file(file)?;
    }

    Ok(SessionAction {
        original_path: file.to_path_buf(),
        new_path,
    })
}

/// Writes `target` as `first_line` followed by the lines of `source`, without
/// the ones that `is_replaced` picks. The others are kept byte for byte.
fn rewrite_session(
    source: &Path,
    target: &Path,
    first_line: &Value,
    is_replaced: impl Fn(&Value) -> bool,
) -> Result<()> {
    let mut reader = BufReader::new(File::open(source)?);
    write_like(source, target, |out| {
        writeln!(out, "{first_line}")?;
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line)? > 0 {
            if !serde_json::from_slice(&line).is_ok_and(|value| is_replaced(&value)) {
                out.write_all(&line)?;
                if !line.ends_with(b"\n") {
                    out.write_all(b"\n")?;
                }
            }
            line.clear();
        }
        Ok(())
    })
}

fn has_type(line: &Value, kind: &str) -> bool {
    line.get("type").and_then(Value::as_str) == Some(kind)
}

fn only_records_path(line: &Value) -> bool {
    has_type(line, "metadata")
        && line.as_object().is_some_and(|fields| {
            fields
                .keys()
                .all(|key| matches!(key.as_str(), "type" | "cwd" | "workspace" | "path"))
        })
}

/// Duplicate a session file with a new UUID and marked as a copy.
pub fn duplicate_session(file: &Path, original_summary: Option<&str>) -> Result<SessionAction> {
    if !file.exists() {
        return Err(HistoryError::SessionNotFound(file.to_path_buf()));
    }

    let new_id = generate_uuid();
    let extension = file.extension().and_then(|s| s.to_str()).unwrap_or("jsonl");
    let parent = file.parent().unwrap_or_else(|| Path::new("."));
    let new_path = parent.join(format!("{}.{}", new_id, extension));

    if new_path.exists() {
        return Err(HistoryError::DestinationExists(new_path));
    }

    let original_id = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown");

    let mut source = File::open(file)?;
    write_like(file, &new_path, |dest| {
        let new_summary = match original_summary {
            Some(s) if !s.is_empty() => format!("(Copy) {}", s),
            _ => format!("(Copy) {}", original_id),
        };

        let summary_json = serde_json::json!({
            "type": "summary",
            "summary": new_summary
        });
        writeln!(dest, "{}", summary_json)?;

        std::io::copy(&mut source, dest)?;

        let dup_msg = serde_json::json!({
            "type": "assistant",
            "message": {
                "role": "assistant",
                "content": format!("Session duplicated from {}", original_id)
            }
        });
        writeln!(dest, "{}", dup_msg)?;
        Ok(())
    })?;

    Ok(SessionAction {
        original_path: file.to_path_buf(),
        new_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn create_test_session(dir: &Path, id: &str, content: &str) -> PathBuf {
        let path = dir.join(format!("{}.jsonl", id));
        let mut f = File::create(&path).unwrap();
        write!(f, "{}", content).unwrap();
        path
    }

    #[test]
    fn test_generate_uuid() {
        let uuid1 = generate_uuid();
        let uuid2 = generate_uuid();
        assert_ne!(uuid1, uuid2);
        assert_eq!(uuid1.len(), 36); // UUID format: 8-4-4-4-12
    }

    #[test]
    fn test_rename_session() {
        let tmp = TempDir::new().unwrap();
        let content = r#"{"type":"summary","summary":"Old summary"}
{"type":"user","message":{"role":"user","content":"Hello"}}
"#;
        let path = create_test_session(tmp.path(), "test-session", content);

        rename_session(&path, "New summary").unwrap();

        let new_content = fs::read_to_string(&path).unwrap();
        assert!(new_content.contains("New summary"));
        assert!(!new_content.contains("Old summary"));
        assert!(new_content.contains("Hello"));
    }

    #[test]
    fn rename_keeps_unreadable_lines_byte_for_byte() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("s.jsonl");
        fs::write(&path, b"{\"type\":\"user\"}\r\n\xff\xfe\n{\"cut\": ").unwrap();

        rename_session(&path, "New").unwrap();

        let kept = fs::read(&path).unwrap();
        let (_, rest) = kept.split_at(kept.iter().position(|b| *b == b'\n').unwrap() + 1);
        assert_eq!(rest, b"{\"type\":\"user\"}\r\n\xff\xfe\n{\"cut\": \n");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1, "nothing left");
    }

    #[cfg(unix)]
    #[test]
    fn rewritten_and_copied_sessions_stay_private() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let tmp = TempDir::new().unwrap();
        let projects = tmp.path().join("projects");
        let here = projects.join(encode_path_to_dir_name("/here"));
        fs::create_dir_all(&here).unwrap();
        let path = create_test_session(&here, "s", "{\"type\":\"user\"}\n");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

        rename_session(&path, "New").unwrap();
        assert_eq!(mode(&path), 0o600);
        repath_session(&path, "/here", &projects).unwrap();
        assert_eq!(mode(&path), 0o600);
        let copy = duplicate_session(&path, None).unwrap().new_path;
        assert_eq!(mode(&copy), 0o600);
        let moved = repath_session(&path, "/there", &projects).unwrap().new_path;
        assert_eq!(mode(&moved), 0o600);
        assert!(!path.exists());
    }

    #[test]
    fn test_duplicate_session() {
        let tmp = TempDir::new().unwrap();
        let content = r#"{"type":"user","message":{"role":"user","content":"Hello"}}
"#;
        let path = create_test_session(tmp.path(), "original-id", content);

        let result = duplicate_session(&path, Some("Test session")).unwrap();

        assert!(result.new_path.exists());
        assert_ne!(result.original_path, result.new_path);

        let new_content = fs::read_to_string(&result.new_path).unwrap();
        assert!(new_content.contains("(Copy) Test session"));
        assert!(new_content.contains("Hello"));
        assert!(new_content.contains("Session duplicated from original-id"));
    }

    #[test]
    fn test_archive_and_unarchive() {
        let tmp = TempDir::new().unwrap();
        let projects_dir = tmp.path().join("projects");
        let project_subdir = projects_dir.join("-test-project");
        fs::create_dir_all(&project_subdir).unwrap();

        let content = r#"{"type":"user","message":{"role":"user","content":"Hello"}}
"#;
        let path = create_test_session(&project_subdir, "test-session", content);

        // Archive
        let archive_result = archive_session(&path, &projects_dir).unwrap();
        assert!(!path.exists());
        assert!(archive_result.new_path.exists());

        // Unarchive
        let archive_dir = archive_root_dir(&projects_dir);
        let unarchive_result =
            unarchive_session(&archive_result.new_path, &archive_dir, &projects_dir).unwrap();
        assert!(unarchive_result.new_path.exists());
        assert!(!archive_result.new_path.exists());
    }
}
