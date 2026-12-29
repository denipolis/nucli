use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::Context;
use notify::event::{AccessKind, AccessMode};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::store::Store;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
enum Touch {
    Files,
    Git,
    Commits,
}

#[derive(Default)]
struct GitDirs {
    own: Option<PathBuf>,
    common: Option<PathBuf>,
}

impl GitDirs {
    fn of(project: &Path) -> GitDirs {
        let Some(own) = outside_git_dir(project).map(|dir| dir.canonicalize().unwrap_or(dir)) else {
            return GitDirs::default();
        };
        let common = std::fs::read_to_string(own.join("commondir")).ok().map(|text| own.join(text.trim()));
        GitDirs { common: common.map(|dir| dir.canonicalize().unwrap_or(dir)), own: Some(own) }
    }
}

fn plain(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    text.strip_prefix("//?/").map(String::from).unwrap_or(text)
}

fn in_git(rest: &str) -> Option<Touch> {
    let rest = rest.strip_prefix("worktrees/").and_then(|rest| rest.split_once('/')).map_or(rest, |(_, rest)| rest);
    match rest {
        "index" => Some(Touch::Git),
        "HEAD" => Some(Touch::Commits),
        _ => is_ref(rest).then_some(Touch::Commits),
    }
}

fn is_ref(rest: &str) -> bool {
    rest == "packed-refs" || rest.starts_with("refs/") || rest.starts_with("reftable/")
}

fn touch(path: &Path, dirs: &GitDirs) -> Option<Touch> {
    let text = plain(path);
    if text.ends_with(".lock") {
        return None;
    }
    let within = |dir: &Option<PathBuf>| {
        let dir = plain(dir.as_deref()?);
        text.strip_prefix(&dir)?.strip_prefix('/').map(String::from)
    };
    if let Some(rest) = within(&dirs.own) {
        return in_git(&rest);
    }
    if let Some(rest) = within(&dirs.common) {
        return is_ref(&rest).then_some(Touch::Commits);
    }
    match text.split_once("/.git/") {
        Some((_, rest)) => in_git(rest),
        None => {
            let built = ["/node_modules/", "/target/debug/", "/target/release/"];
            (!built.iter().any(|folder| text.contains(folder))).then_some(Touch::Files)
        }
    }
}

fn outside_git_dir(project: &Path) -> Option<PathBuf> {
    let mut current = project.to_path_buf();
    let mut first = true;
    loop {
        let dot_git = current.join(".git");
        if dot_git.is_dir() {
            return if first { None } else { Some(dot_git) };
        }
        if dot_git.is_file() {
            let text = std::fs::read_to_string(&dot_git).ok()?;
            let target = text.trim().strip_prefix("gitdir:")?.trim().to_string();
            let target = PathBuf::from(target);
            return Some(if target.is_absolute() { target } else { current.join(target) });
        }
        first = false;
        if !current.pop() {
            return None;
        }
    }
}

fn writes(kind: &EventKind) -> bool {
    !kind.is_access() || *kind == EventKind::Access(AccessKind::Close(AccessMode::Write))
}

fn watch(project: &Path, sender: UnboundedSender<(PathBuf, Touch)>) -> Option<RecommendedWatcher> {
    let root = project.to_path_buf();
    let dirs = GitDirs::of(project);
    let outside: Vec<PathBuf> = dirs.own.iter().chain(&dirs.common).cloned().collect();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let own = |path: &PathBuf| {
            touch(path, &dirs)
                .filter(|_| !path.strip_prefix(&root).is_ok_and(|rest| rest.starts_with(crate::worktree::FOLDER)))
        };
        if let Ok(event) = event
            && writes(&event.kind)
            && let Some(touch) = event.paths.iter().filter_map(own).max()
        {
            let _ = sender.unbounded_send((root.clone(), touch));
        }
    })
    .ok()?;
    watcher.watch(project, RecursiveMode::Recursive).ok()?;
    for dir in outside {
        let _ = watcher.watch(&dir, RecursiveMode::Recursive);
    }
    Some(watcher)
}

#[derive(Default)]
pub struct Watchers {
    active: HashMap<PathBuf, RecommendedWatcher>,
    sender: Option<UnboundedSender<(PathBuf, Touch)>>,
}

impl Store {
    pub fn start_watching(&mut self, cx: &mut Context<Self>) {
        let (sender, mut receiver) = unbounded::<(PathBuf, Touch)>();
        self.watchers.sender = Some(sender);
        cx.spawn(async move |this, cx| {
            while let Some(first) = receiver.next().await {
                let mut changed = HashSet::from([first]);
                cx.background_executor().timer(Duration::from_millis(250)).await;
                while let Ok(path) = receiver.try_recv() {
                    changed.insert(path);
                }
                let result = this.update(cx, |store, cx| {
                    for (path, touch) in &changed {
                        *store.revisions.entry(path.clone()).or_insert(0) += 1;
                        if *touch >= Touch::Git {
                            *store.git_revisions.entry(path.clone()).or_insert(0) += 1;
                        }
                        if *touch == Touch::Commits {
                            *store.commit_revisions.entry(path.clone()).or_insert(0) += 1;
                        }
                    }
                    let changed: Vec<PathBuf> =
                        changed.into_iter().map(|(path, _)| path).collect::<HashSet<_>>().into_iter().collect();
                    store.refresh_reviews(&changed, cx);
                    store.refresh_diffstats(changed, cx);
                    cx.notify();
                });
                if result.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn sync_watchers(&mut self) {
        let wanted: HashSet<PathBuf> = self
            .workspaces
            .iter()
            .filter(|workspace| self.windows.contains_key(&workspace.id))
            .flat_map(|workspace| workspace.projects.iter().filter(|project| project.away().is_none()))
            .map(|project| project.path.clone())
            .collect();
        self.watchers.active.retain(|path, _| wanted.contains(path));
        let Some(sender) = self.watchers.sender.clone() else { return };
        for path in wanted {
            if !self.watchers.active.contains_key(&path)
                && let Some(watcher) = watch(&path, sender.clone())
            {
                self.watchers.active.insert(path, watcher);
            }
        }
    }

    pub fn revision(&self, path: &Path) -> u64 {
        self.revisions.get(path).copied().unwrap_or(0)
    }

    pub fn git_revision(&self, path: &Path) -> u64 {
        self.git_revisions.get(path).copied().unwrap_or(0)
    }

    pub fn commit_revision(&self, path: &Path) -> u64 {
        self.commit_revisions.get(path).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_files_git_and_commits_apart() {
        let none = GitDirs::default();
        let seen = |path: &str| touch(Path::new(path), &none);
        assert_eq!(seen("/p/src/git.rs"), Some(Touch::Files));
        assert_eq!(seen("/p/.git/index"), Some(Touch::Git));
        for path in ["HEAD", "refs/heads/main", "refs/remotes/origin/main", "packed-refs", "worktrees/wt/HEAD"] {
            assert_eq!(seen(&format!("/p/.git/{path}")), Some(Touch::Commits), "{path}");
        }
        for path in ["objects/ab/cd", "index.lock", "worktrees/wt/logs/HEAD", "FETCH_HEAD"] {
            assert_eq!(seen(&format!("/p/.git/{path}")), None, "{path}");
        }
        assert_eq!(seen("/p/node_modules/x/y.js"), None);
    }

    #[test]
    fn reading_a_file_is_no_change() {
        let open = AccessKind::Open(AccessMode::Any);
        for kind in [open, AccessKind::Read, AccessKind::Close(AccessMode::Read)] {
            assert!(!writes(&EventKind::Access(kind)), "{kind:?}");
        }
        assert!(writes(&EventKind::Access(AccessKind::Close(AccessMode::Write))));
        assert!(writes(&EventKind::Any) && writes(&EventKind::Create(notify::event::CreateKind::File)));
    }

    #[test]
    fn sees_commits_of_a_linked_worktree() {
        let base = std::env::temp_dir().join(format!("nucli-watch-{}", uuid::Uuid::new_v4()));
        let (main, tree) = (base.join("garden"), base.join("tree"));
        std::fs::create_dir_all(&main).unwrap();
        let git = |args: &[&str]| crate::git::run_checked(&main, args).unwrap();
        git(&["init", "--separate-git-dir", &base.join("bare").to_string_lossy()]);
        git(&["-c", "user.name=a", "-c", "user.email=a@b.c", "commit", "--allow-empty", "-m", "seeds"]);
        git(&["worktree", "add", &tree.to_string_lossy()]);
        let dirs = GitDirs::of(&tree);
        let (own, common) = (dirs.own.clone().unwrap(), dirs.common.clone().unwrap());
        assert_eq!(touch(&own.join("HEAD"), &dirs), Some(Touch::Commits));
        assert_eq!(touch(&own.join("index"), &dirs), Some(Touch::Git));
        assert_eq!(touch(&common.join("refs/heads/tree"), &dirs), Some(Touch::Commits));
        assert_eq!(touch(&common.join("index"), &dirs), None);
        assert_eq!(touch(&common.join("objects/ab/cd"), &dirs), None);
        assert_eq!(touch(&tree.join("a.txt"), &dirs), Some(Touch::Files));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
