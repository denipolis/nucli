use std::path::{Path, PathBuf};

use crate::git;
use crate::persist::Worktree;

pub fn slug(text: &str) -> String {
    let words: Vec<String> = text
        .to_lowercase()
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(String::from)
        .collect();
    let mut slug = String::new();
    for word in words {
        if !slug.is_empty() && slug.len() + word.len() >= 40 {
            break;
        }
        if !slug.is_empty() {
            slug.push('-');
        }
        slug.push_str(&word[..word.len().min(40)]);
    }
    slug
}

pub const FOLDER: &str = ".worktrees";

fn folder(project: &Path, branch: &str) -> PathBuf {
    project.join(FOLDER).join(branch)
}

fn exclude(project: &Path) -> Result<(), String> {
    let file = project.join(git::run_checked(project, &["rev-parse", "--git-path", "info/exclude"])?.trim());
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let line = format!("/{FOLDER}/");
    if text.lines().any(|known| known.trim() == line) {
        return Ok(());
    }
    let separator = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
    file.parent().map(std::fs::create_dir_all).transpose().map_err(|error| error.to_string())?;
    std::fs::write(&file, format!("{text}{separator}{line}\n"))
        .map_err(|error| format!("Could not hide {FOLDER} from git in {}: {error}", file.display()))
}

fn has_branch(project: &Path, branch: &str) -> bool {
    git::run(project, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_some()
}

pub fn add(project: &Path, name: &str, fallback: &str) -> Result<Worktree, String> {
    let shown = project.display();
    let top = git::run_checked(project, &["rev-parse", "--show-toplevel"])
        .map_err(|_| format!("{shown} is not a git repository, so it cannot have worktrees."))?;
    let top = PathBuf::from(top.trim());
    if std::fs::canonicalize(&top).ok() != std::fs::canonicalize(project).ok() {
        return Err(format!(
            "--worktree needs a project at the top of its git repository; {shown} is inside {}.",
            top.display()
        ));
    }
    exclude(project)?;
    let taken = |branch: &str| has_branch(project, branch) || folder(project, branch).exists();
    let branch = if taken(name) { format!("{name}-{fallback}") } else { name.to_string() };
    let path = folder(project, &branch);
    git::run_checked(project, &["worktree", "add", "-b", &branch, &path.to_string_lossy()])
        .map_err(|error| format!("Could not make the worktree {}: {error}", path.display()))?;
    Ok(Worktree { path, branch })
}

fn dirty(dir: &Path, untracked: bool) -> Result<Vec<String>, String> {
    let mode = if untracked { "--untracked-files=all" } else { "--untracked-files=no" };
    let output = git::run_checked(dir, &["status", "--porcelain", mode])?;
    Ok(output.lines().map(|line| line.get(3..).unwrap_or(line).to_string()).collect())
}

fn listed(files: &[String]) -> String {
    let mut text = files.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
    if files.len() > 8 {
        text.push_str(&format!(" and {} more", files.len() - 8));
    }
    text
}

#[derive(Debug, PartialEq)]
pub struct Landed {
    pub target: String,
    pub commits: usize,
}

pub fn land(project: &Path, worktree: &Worktree) -> Result<Landed, String> {
    let (path, branch) = (&worktree.path, &worktree.branch);
    let target = git::run_checked(project, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .map(|target| target.trim().to_string())
        .map_err(|_| {
            "The project is not on a branch (detached HEAD): check out the branch to land on first.".to_string()
        })?;
    if !path.is_dir() {
        return Err(format!("The worktree {} is gone.", path.display()));
    }
    let current = git::run(path, &["symbolic-ref", "--quiet", "--short", "HEAD"]).map(|name| name.trim().to_string());
    if current.as_deref() != Some(branch.as_str()) {
        return Err(format!(
            "The worktree {} is not on its branch {branch}: finish or abort the rebase, merge or checkout in progress there and switch back to {branch}, then run nucli land again.",
            path.display()
        ));
    }
    let main = dirty(project, false)?;
    if !main.is_empty() {
        return Err(format!(
            "The project's working tree has uncommitted changes ({}): commit or stash them first; Nucli lands only onto a clean tree.",
            listed(&main)
        ));
    }
    let own = dirty(path, true)?;
    if !own.is_empty() {
        return Err(format!(
            "The worktree of {branch} has uncommitted changes ({}): the agent commits or removes them first, so nothing is lost when the worktree goes.",
            listed(&own)
        ));
    }
    if let Err(error) = git::run_checked(path, &["rebase", &target]) {
        let conflicts: Vec<String> = git::run(path, &["diff", "--name-only", "--diff-filter=U"])
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect();
        let _ = git::run(path, &["rebase", "--abort"]);
        let why = if conflicts.is_empty() { error } else { format!("conflicts in {}", listed(&conflicts)) };
        return Err(format!(
            "{branch} does not rebase cleanly onto {target} ({why}). Nothing changed: the rebase was undone. Have the agent run `git rebase {target}` in its worktree, resolve the conflicts and finish the rebase, then run nucli land again."
        ));
    }
    let range = format!("{target}..{branch}");
    let commits =
        git::run(project, &["rev-list", "--count", &range]).and_then(|count| count.trim().parse().ok()).unwrap_or(0);
    git::run_checked(project, &["merge", "--ff-only", "--quiet", branch]).map_err(|error| {
        format!("{branch} is rebased onto {target}, but {target} did not fast-forward to it: {error}")
    })?;
    Ok(Landed { target, commits })
}

pub fn project_of(folder: &Path) -> Option<&Path> {
    let parent = folder.parent()?;
    if parent.file_name()? != FOLDER {
        return None;
    }
    parent.parent()
}

pub fn of(project: &Path, folder: &Path) -> Option<Worktree> {
    if project_of(folder)? != project {
        return None;
    }
    Some(Worktree { path: folder.to_path_buf(), branch: folder.file_name()?.to_string_lossy().into_owned() })
}

pub fn repair(project: &Path, worktree: &Worktree) -> Result<(), String> {
    if worktree.path.is_dir() || !has_branch(project, &worktree.branch) {
        return Ok(());
    }
    git::run_checked(project, &["worktree", "prune"])?;
    git::run_checked(project, &["worktree", "add", &worktree.path.to_string_lossy(), &worktree.branch])?;
    Ok(())
}

pub fn remove(project: &Path, worktree: &Worktree) -> Result<(), String> {
    git::run_checked(project, &["worktree", "remove", &worktree.path.to_string_lossy()])?;
    git::run_checked(project, &["branch", "-d", &worktree.branch])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> PathBuf {
        let base = std::env::temp_dir().join(format!("nucli-worktree-{}", uuid::Uuid::new_v4()));
        let dir = base.join("app");
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| git::run_checked(&dir, args).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "t@t"]);
        git(&["config", "user.name", "t"]);
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "init"]);
        dir
    }

    fn commit(dir: &Path, file: &str, text: &str) {
        std::fs::write(dir.join(file), text).unwrap();
        git::run_checked(dir, &["add", "."]).unwrap();
        git::run_checked(dir, &["commit", "-qm", file]).unwrap();
    }

    fn head(dir: &Path, name: &str) -> String {
        git::run_checked(dir, &["rev-parse", name]).unwrap().trim().to_string()
    }

    #[test]
    fn names_the_branch_after_the_task() {
        assert_eq!(slug("Faster search results!"), "faster-search-results");
        assert_eq!(slug("  Über   theme_2 "), "ber-theme-2");
        assert_eq!(slug("--"), "");
        assert!(slug(&"word ".repeat(20)).len() < 40);
    }

    #[test]
    fn makes_a_worktree_inside_the_project_hidden_from_git() {
        let dir = repo();
        let worktree = add(&dir, "theme", "3f2a9c1d").unwrap();
        assert_eq!(worktree, Worktree { path: dir.join(".worktrees/theme"), branch: "theme".into() });
        assert!(worktree.path.join("a.txt").is_file());
        let again = add(&dir, "theme", "3f2a9c1d").unwrap();
        assert_eq!(again.branch, "theme-3f2a9c1d");
        let excluded = std::fs::read_to_string(dir.join(".git/info/exclude")).unwrap();
        assert_eq!(excluded.matches("/.worktrees/").count(), 1);
        assert_eq!(git::run_checked(&dir, &["status", "--porcelain"]).unwrap(), "");
        let nested = add(&worktree.path, "tests", "x").unwrap();
        assert_eq!(nested.path, worktree.path.join(".worktrees/tests"));
        assert!(std::fs::read_to_string(dir.join(".git/info/exclude")).unwrap().contains("/.worktrees/"));
        assert!(add(&dir.join("sub"), "x", "y").is_err());
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        assert!(add(&dir.join("sub"), "x", "y").unwrap_err().contains("top of its git repository"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn brings_back_a_missing_worktree_on_its_branch() {
        let dir = repo();
        let worktree = add(&dir, "theme", "id").unwrap();
        commit(&worktree.path, "b.txt", "b\n");
        assert_eq!(project_of(&worktree.path), Some(dir.as_path()));
        assert_eq!(of(&dir, &worktree.path), Some(worktree.clone()));
        assert_eq!(of(&dir, &dir), None);
        assert_eq!(of(&dir.join("other"), &worktree.path), None);
        std::fs::remove_dir_all(&worktree.path).unwrap();
        repair(&dir, &worktree).unwrap();
        assert!(worktree.path.join("b.txt").is_file());
        assert_eq!(head(&worktree.path, "HEAD"), head(&dir, "theme"));
        repair(&dir, &worktree).unwrap();
        let gone = Worktree { path: dir.join(".worktrees/gone"), branch: "gone".into() };
        repair(&dir, &gone).unwrap();
        assert!(!gone.path.exists());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn lands_a_branch_on_the_current_branch() {
        let dir = repo();
        let worktree = add(&dir, "theme", "id").unwrap();
        commit(&worktree.path, "b.txt", "b\n");
        commit(&dir, "c.txt", "c\n");
        assert_eq!(land(&dir, &worktree).unwrap(), Landed { target: "main".into(), commits: 1 });
        assert_eq!(head(&dir, "main"), head(&dir, "theme"));
        assert!(dir.join("b.txt").is_file() && dir.join("c.txt").is_file());
        remove(&dir, &worktree).unwrap();
        assert!(!worktree.path.exists() && !has_branch(&dir, "theme"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn refuses_to_land_onto_a_dirty_tree() {
        let dir = repo();
        let worktree = add(&dir, "theme", "id").unwrap();
        commit(&worktree.path, "b.txt", "b\n");
        std::fs::write(dir.join("a.txt"), "edited\n").unwrap();
        let before = head(&dir, "main");
        assert!(land(&dir, &worktree).unwrap_err().contains("project's working tree has uncommitted changes (a.txt)"));
        std::fs::write(dir.join("untracked.txt"), "x").unwrap();
        git::run_checked(&dir, &["checkout", "a.txt"]).unwrap();
        std::fs::write(worktree.path.join("loose.txt"), "x").unwrap();
        assert!(land(&dir, &worktree).unwrap_err().contains("worktree of theme has uncommitted changes (loose.txt)"));
        assert_eq!(head(&dir, "main"), before);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn refuses_to_land_a_branch_that_conflicts() {
        let dir = repo();
        let worktree = add(&dir, "theme", "id").unwrap();
        commit(&worktree.path, "a.txt", "one\ntheme\n");
        commit(&dir, "a.txt", "one\nmain\n");
        let (main, theme) = (head(&dir, "main"), head(&dir, "theme"));
        let error = land(&dir, &worktree).unwrap_err();
        assert!(error.contains("conflicts in a.txt") && error.contains("git rebase main"), "{error}");
        assert_eq!((head(&dir, "main"), head(&dir, "theme")), (main, theme));
        assert!(dirty(&worktree.path, true).unwrap().is_empty());
        assert!(git::run(&worktree.path, &["symbolic-ref", "-q", "HEAD"]).is_some());
        git::run_checked(&dir, &["checkout", "-q", "--detach"]).unwrap();
        assert!(land(&dir, &worktree).unwrap_err().contains("detached HEAD"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
