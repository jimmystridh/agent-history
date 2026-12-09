//! Projects: the git repository a Session ran in (worktrees count as their
//! main repository), or its Working directory when there is no repository.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Project {
    Repository(PathBuf),
    Directory(PathBuf),
    /// Sessions that recorded no Working directory.
    Unknown,
}

impl Project {
    pub fn name(&self) -> String {
        match self {
            Self::Repository(path) | Self::Directory(path) => path
                .file_name()
                .and_then(|name| name.to_str())
                .map(String::from)
                .unwrap_or_else(|| path.display().to_string()),
            Self::Unknown => "No directory".into(),
        }
    }

    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Repository(path) | Self::Directory(path) => Some(path),
            Self::Unknown => None,
        }
    }
}

/// Resolves Working directories to Projects, remembering every directory it
/// has looked at: resolution touches the filesystem.
#[derive(Debug, Default)]
pub struct ProjectResolver {
    cache: Mutex<HashMap<PathBuf, Project>>,
}

impl ProjectResolver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn resolve(&self, working_directory: Option<&str>) -> Project {
        let Some(cwd) = working_directory
            .map(str::trim)
            .filter(|cwd| !cwd.is_empty())
        else {
            return Project::Unknown;
        };
        let cwd = PathBuf::from(cwd);
        if let Some(project) = self.cache.lock().expect("project cache").get(&cwd) {
            return project.clone();
        }
        let project = resolve_uncached(&cwd);
        self.cache
            .lock()
            .expect("project cache")
            .insert(cwd, project.clone());
        project
    }
}

fn resolve_uncached(cwd: &Path) -> Project {
    // A dotfiles repository in $HOME would otherwise swallow every
    // non-repository directory below it.
    let home = dirs::home_dir();
    for dir in cwd.ancestors() {
        if home.as_deref() == Some(dir) && dir != cwd {
            break;
        }
        let dot_git = dir.join(".git");
        let Ok(metadata) = fs::symlink_metadata(&dot_git) else {
            continue;
        };
        // Canonical paths, so a checkout and its worktrees (whose git files
        // hold resolved paths) name the same Project.
        if metadata.is_dir() {
            return Project::Repository(canonical_or_same(dir));
        }
        if metadata.is_file() {
            return Project::Repository(
                main_repository_of_worktree(dir, &dot_git)
                    .unwrap_or_else(|| canonical_or_same(dir)),
            );
        }
    }
    Project::Directory(cwd.to_path_buf())
}

fn canonical_or_same(dir: &Path) -> PathBuf {
    fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

/// A worktree's `.git` file names its private git dir, whose `commondir`
/// points at the main repository's git dir. Submodules have no `commondir`
/// and stay Projects of their own.
fn main_repository_of_worktree(worktree: &Path, dot_git: &Path) -> Option<PathBuf> {
    let content = fs::read_to_string(dot_git).ok()?;
    let git_dir = content.trim().strip_prefix("gitdir:")?.trim();
    let git_dir = worktree.join(git_dir);
    let common = fs::read_to_string(git_dir.join("commondir")).ok()?;
    let common_dir = fs::canonicalize(git_dir.join(common.trim())).ok()?;
    if common_dir.file_name().is_some_and(|name| name == ".git") {
        return common_dir.parent().map(Path::to_path_buf);
    }
    // A bare repository (`repo.git`) shared by worktrees.
    let name = common_dir.file_name()?.to_str()?;
    Some(common_dir.with_file_name(name.trim_end_matches(".git")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn canonical(path: &Path) -> PathBuf {
        fs::canonicalize(path).expect("canonical")
    }

    #[test]
    fn subdirectory_resolves_to_repository_root() {
        let temp = TempDir::new().expect("tempdir");
        let repo = temp.path().join("repo");
        fs::create_dir_all(repo.join(".git")).expect("git dir");
        fs::create_dir_all(repo.join("crates/lib")).expect("subdir");

        let project = ProjectResolver::new().resolve(repo.join("crates/lib").to_str());
        assert_eq!(project, Project::Repository(canonical(&repo)));
        assert_eq!(project.name(), "repo");
    }

    #[test]
    fn worktree_resolves_to_main_repository() {
        let temp = TempDir::new().expect("tempdir");
        let repo = temp.path().join("repo");
        let private = repo.join(".git/worktrees/feature");
        fs::create_dir_all(&private).expect("worktree git dir");
        fs::write(private.join("commondir"), "../..\n").expect("commondir");
        let worktree = temp.path().join("elsewhere/feature");
        fs::create_dir_all(&worktree).expect("worktree");
        fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", private.display()),
        )
        .expect(".git file");

        let project = ProjectResolver::new().resolve(worktree.to_str());
        assert_eq!(project, Project::Repository(canonical(&repo)));
    }

    #[test]
    fn submodule_is_its_own_project() {
        let temp = TempDir::new().expect("tempdir");
        let repo = temp.path().join("repo");
        let module_git = repo.join(".git/modules/sub");
        fs::create_dir_all(&module_git).expect("module git dir");
        let sub = repo.join("sub");
        fs::create_dir_all(&sub).expect("sub");
        fs::write(sub.join(".git"), "gitdir: ../.git/modules/sub\n").expect(".git file");

        assert_eq!(
            ProjectResolver::new().resolve(sub.to_str()),
            Project::Repository(canonical(&sub))
        );
    }

    #[test]
    fn missing_or_absent_directories_fall_back() {
        let resolver = ProjectResolver::new();
        assert_eq!(resolver.resolve(None), Project::Unknown);
        assert_eq!(resolver.resolve(Some("  ")), Project::Unknown);
        assert_eq!(
            resolver.resolve(Some("/definitely/not/here")),
            Project::Directory(PathBuf::from("/definitely/not/here"))
        );
    }
}
