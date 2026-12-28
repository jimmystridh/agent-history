use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use agent_history_lib::{ConversationMeta, Project, ProjectResolver};

const LOOKUP_THREADS: usize = 4;
const GROUPING_BUDGET: Duration = Duration::from_millis(40);

struct Lookup {
    cwd: String,
    done: mpsc::Sender<()>,
}

struct Pool {
    jobs: mpsc::Sender<Lookup>,
    // None marks a lookup in progress, including a stalled filesystem call.
    paths: Arc<Mutex<HashMap<String, Option<Project>>>>,
}

/// Live and archived catalogs share a bounded set of workers. Snapshots and
/// fixtures can resolve inline for deterministic grouping.
#[derive(Default)]
pub struct Projects(Option<Pool>);

impl Projects {
    pub fn background(changed: impl Fn() + Send + Sync + 'static) -> Self {
        Self::spawn(|cwd| ProjectResolver::new().resolve(Some(cwd)), changed)
    }

    pub(super) fn spawn(
        resolve: impl Fn(&str) -> Project + Send + Sync + 'static,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let (jobs, inbox) = mpsc::channel::<Lookup>();
        let inbox = Arc::new(Mutex::new(inbox));
        let paths = Arc::new(Mutex::new(HashMap::new()));
        let resolve = Arc::new(resolve);
        let changed = Arc::new(changed);
        for _ in 0..LOOKUP_THREADS {
            let inbox = inbox.clone();
            let paths = paths.clone();
            let resolve = resolve.clone();
            let changed = changed.clone();
            std::thread::Builder::new()
                .name("project-lookup".into())
                .spawn(move || loop {
                    let request = inbox.lock().unwrap().recv();
                    let Ok(Lookup { cwd, done }) = request else {
                        break;
                    };
                    let project = resolve(&cwd);
                    let regroup = !matches!(&project, Project::Directory(path) if path == std::path::Path::new(&cwd));
                    paths.lock().unwrap().insert(cwd, Some(project));
                    if done.send(()).is_err() && regroup {
                        changed();
                    }
                })
                .expect("spawn project lookup");
        }
        Self(Some(Pool { jobs, paths }))
    }

    pub fn resolve(&self, sessions: &[ConversationMeta]) -> Vec<Project> {
        let Some(pool) = &self.0 else {
            let resolver = ProjectResolver::new();
            return sessions
                .iter()
                .map(|m| resolver.resolve(m.path.as_deref()))
                .collect();
        };
        fn cwd(m: &ConversationMeta) -> &str {
            m.path.as_deref().unwrap_or_default().trim()
        }
        let (done, completed) = mpsc::channel();
        {
            let mut paths = pool.paths.lock().unwrap();
            for meta in sessions {
                let path = cwd(meta);
                if path.is_empty() || paths.contains_key(path) {
                    continue;
                }
                paths.insert(path.to_owned(), None);
                let _ = pool.jobs.send(Lookup {
                    cwd: path.to_owned(),
                    done: done.clone(),
                });
            }
        }
        drop(done);
        // Wait once per batch. A blocked mount must never hold up a refresh.
        let start = Instant::now();
        while let Some(left) = GROUPING_BUDGET.checked_sub(start.elapsed()) {
            if completed.recv_timeout(left).is_err() {
                break;
            }
        }
        drop(completed);
        let paths = pool.paths.lock().unwrap();
        sessions
            .iter()
            .map(|meta| {
                let path = cwd(meta);
                if path.is_empty() {
                    Project::Unknown
                } else {
                    paths
                        .get(path)
                        .cloned()
                        .flatten()
                        .unwrap_or_else(|| Project::Directory(path.into()))
                }
            })
            .collect()
    }
}
