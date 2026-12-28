use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{HistoryError, Result};

/// agent-history's own data (search index, backups): `$XDG_DATA_HOME/agent-history`,
/// defaulting to `~/.local/share/agent-history` on every platform.
pub fn data_dir() -> PathBuf {
    xdg_dir("XDG_DATA_HOME", &[".local", "share"])
}

/// agent-history's settings: `$XDG_CONFIG_HOME/agent-history`, defaulting to
/// `~/.config/agent-history`.
pub fn config_dir() -> PathBuf {
    xdg_dir("XDG_CONFIG_HOME", &[".config"])
}

fn xdg_dir(variable: &str, fallback: &[&str]) -> PathBuf {
    let base = std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| {
            fallback.iter().fold(
                dirs::home_dir().unwrap_or_else(|| PathBuf::from("")),
                |path, part| path.join(part),
            )
        });
    base.join("agent-history")
}

pub(crate) fn harness_home(variable: &str, default: &str) -> PathBuf {
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(default))
}

/// Returns the archive directory path for the given projects directory.
/// The archive directory is a sibling of the projects directory named "projects-archive".
pub fn archive_root_dir(projects_dir: &Path) -> PathBuf {
    projects_dir.with_file_name("projects-archive")
}

/// The name Claude Code gives a working directory's folder under
/// `~/.claude/projects`: every character but an ASCII letter or digit becomes
/// `-`, so `/Users/me/my_app` is `-Users-me-my-app` and `C:\work` is
/// `C--work`.
pub fn encode_path_to_dir_name(path: &str) -> String {
    path.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Compute the relative path of a file within a projects directory.
/// Returns an error if the file is not within the projects directory.
pub fn compute_relative_path(source: &Path, projects_dir: &Path) -> Result<PathBuf> {
    if let Ok(rel) = source.strip_prefix(projects_dir) {
        return Ok(rel.to_path_buf());
    }

    let canonical_source = fs::canonicalize(source)?;
    let canonical_projects = fs::canonicalize(projects_dir)?;

    if let Ok(rel) = canonical_source.strip_prefix(&canonical_projects) {
        return Ok(rel.to_path_buf());
    }

    Err(HistoryError::NotInProjectsDir(source.to_path_buf()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encode_path_to_dir_name() {
        assert_eq!(
            encode_path_to_dir_name("/Users/js/code/project"),
            "-Users-js-code-project"
        );
        assert_eq!(
            encode_path_to_dir_name("/Users/js/code/acme.admin"),
            "-Users-js-code-acme-admin"
        );
        assert_eq!(encode_path_to_dir_name("/"), "-");
        assert_eq!(encode_path_to_dir_name("foo.bar/baz"), "foo-bar-baz");
        assert_eq!(
            encode_path_to_dir_name("/Users/me/My Repo/web_app@2"),
            "-Users-me-My-Repo-web-app-2"
        );
        assert_eq!(
            encode_path_to_dir_name(r"C:\Users\me\repo"),
            "C--Users-me-repo",
            "a Windows path stays one folder name, not an absolute path"
        );
    }

    #[test]
    fn test_archive_root_dir() {
        let projects = PathBuf::from("/Users/js/.claude/projects");
        let archive = archive_root_dir(&projects);
        assert_eq!(archive, PathBuf::from("/Users/js/.claude/projects-archive"));
    }
}
