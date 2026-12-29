use std::path::{Component, Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::{git, worktree};

const MANIFEST: &str = "task.json";
const BUNDLE: &str = "work.bundle";
const FILES: &str = "files";
const NOTES: &str = "handover.md";
pub const LEFT: &str = ".nucli-task.md";
pub const UNCOMMITTED: &str = "The folder of this task has no commits, so there is no branch to hand over. Commit its files first, then move the task again.";

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Manifest {
    pub name: String,
    pub title: String,
    pub agent: String,
    pub command: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mark: String,
    pub work: Option<Work>,
    pub files: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Work {
    pub branch: String,
    pub head: String,
    pub tree: String,
    pub root: String,
}

pub struct Wanted {
    pub folder: PathBuf,
    pub known: Vec<String>,
    pub copy: Vec<String>,
    pub limit: u64,
    pub unlike: Option<String>,
}

fn refs(kind: &str, id: &str) -> String {
    format!("refs/nucli/{kind}/{id}")
}

fn line(dir: &Path, args: &[&str]) -> Option<String> {
    git::run(dir, args).map(|text| text.trim().to_string()).filter(|text| !text.is_empty())
}

fn checked(dir: &Path, args: &[&str]) -> Result<String, String> {
    git::run_checked(dir, args).map(|text| text.trim().to_string())
}

fn snapshot(dir: &Path, head: &str) -> Result<String, String> {
    let index = std::env::temp_dir().join(format!("nucli-index-{}", uuid::Uuid::new_v4()));
    let own = dir.join(checked(dir, &["rev-parse", "--git-path", "index"])?);
    if own.is_file() {
        std::fs::copy(&own, &index).map_err(|error| error.to_string())?;
    }
    let with_index = |args: &[&str]| git::run_with(dir, args, &[("GIT_INDEX_FILE", index.as_os_str())]);
    let tree = with_index(&["add", "-A"]).and_then(|_| with_index(&["write-tree"]));
    let _ = std::fs::remove_file(&index);
    let tree = tree?.trim().to_string();
    if line(dir, &["rev-parse", &format!("{head}^{{tree}}")]).as_deref() == Some(tree.as_str()) {
        return Ok(head.to_string());
    }
    let who = [
        ("GIT_AUTHOR_NAME", "Nucli"),
        ("GIT_AUTHOR_EMAIL", "nucli@localhost"),
        ("GIT_COMMITTER_NAME", "Nucli"),
        ("GIT_COMMITTER_EMAIL", "nucli@localhost"),
        ("GIT_AUTHOR_DATE", "2000-01-01T00:00:00Z"),
        ("GIT_COMMITTER_DATE", "2000-01-01T00:00:00Z"),
    ];
    let who: Vec<(&str, &std::ffi::OsStr)> = who.iter().map(|(name, value)| (*name, value.as_ref())).collect();
    let made = git::run_with(dir, &["commit-tree", &tree, "-p", head, "-m", "Uncommitted changes"], &who)?;
    Ok(made.trim().to_string())
}

fn changed(dir: &Path) -> Result<u64, String> {
    let names = checked(dir, &["ls-files", "-z", "-o", "-m", "--exclude-standard"])?;
    let sizes = names.split('\0').filter(|name| !name.is_empty()).map(|name| dir.join(name).symlink_metadata());
    Ok(sizes.flatten().map(|meta| meta.len()).sum())
}

fn bundle(wanted: &Wanted, out: &Path, id: &str) -> Result<Option<Work>, String> {
    let dir = &wanted.folder;
    let head = checked(dir, &["rev-parse", "--verify", "HEAD"])?;
    let bytes = changed(dir)?;
    if bytes > wanted.limit {
        return Err(too_large(bytes, wanted.limit));
    }
    let tree = snapshot(dir, &head)?;
    if wanted.unlike.as_ref() == Some(&tree) {
        return Ok(None);
    }
    let name = refs("work", id);
    checked(dir, &["update-ref", &name, &tree])?;
    let known: Vec<&String> = wanted
        .known
        .iter()
        .filter(|known| commit(known))
        .filter(|commit| git::run(dir, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_some())
        .collect();
    let path = out.join(BUNDLE).to_string_lossy().into_owned();
    let mut args = vec!["bundle", "create", "-q", &path, &name];
    let remotes = known.is_empty() && line(dir, &["for-each-ref", "--count=1", "refs/remotes"]).is_some();
    args.push("--not");
    match remotes {
        true => args.push("--remotes"),
        false => args.extend(known.iter().map(|commit| commit.as_str())),
    }
    let whole = !remotes && known.is_empty();
    let made = checked(dir, &args[..args.len() - usize::from(whole)]).or_else(|_| {
        let parent = format!("{tree}^");
        checked(dir, &["bundle", "create", "-q", &path, &name, "--not", &parent])
            .or_else(|_| checked(dir, &["bundle", "create", "-q", &path, &name]))
    });
    let _ = git::run(dir, &["update-ref", "-d", &name]);
    made?;
    let root = line(dir, &["rev-list", "--max-parents=0", "HEAD"]);
    Ok(Some(Work {
        branch: line(dir, &["symbolic-ref", "--short", "-q", "HEAD"]).unwrap_or_else(|| "work".into()),
        head,
        tree,
        root: root.and_then(|roots| roots.lines().last().map(String::from)).unwrap_or_default(),
    }))
}

pub fn tar(args: &[&std::ffi::OsStr]) -> Result<(), String> {
    let mut command = Command::new("tar");
    command.args(args).env("COPYFILE_DISABLE", "1").stdin(std::process::Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x08000000);
    let output = command.output().map_err(|error| format!("tar did not start: {error}"))?;
    match output.status.success() {
        true => Ok(()),
        false => Err(format!("tar failed: {}", String::from_utf8_lossy(&output.stderr).trim())),
    }
}

pub fn archive(folder: &Path, out: &Path) -> Result<(), String> {
    let folder = std::fs::canonicalize(folder).map_err(|error| error.to_string())?;
    let (parent, name) = folder.parent().zip(folder.file_name()).ok_or("This folder cannot be copied.")?;
    let name = Path::new(".").join(name);
    tar(&["-cf".as_ref(), out.as_ref(), "-C".as_ref(), parent.as_ref(), name.as_ref()])
}

pub fn extract(archive: &Path, into: &Path) -> Result<(), String> {
    std::fs::create_dir_all(into).map_err(|error| error.to_string())?;
    tar(&["-xf".as_ref(), archive.as_ref(), "-C".as_ref(), into.as_ref()])
}

pub fn size(folder: &Path, limit: u64) -> u64 {
    let mut total = 0;
    let mut open = vec![folder.to_path_buf()];
    while let Some(next) = open.pop() {
        for entry in std::fs::read_dir(next).into_iter().flatten().flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            match meta.is_dir() {
                true => open.push(entry.path()),
                false => total += meta.len(),
            }
            if total > limit {
                return total;
            }
        }
    }
    total
}

fn megabytes(bytes: u64) -> u64 {
    bytes.div_ceil(1000000)
}

fn too_large(bytes: u64, limit: u64) -> String {
    format!("The work is larger than {} MB (over {} MB), so it was not moved.", megabytes(limit), megabytes(bytes))
}

pub fn make(wanted: &Wanted, mut manifest: Manifest, notes: &str, out: &Path) -> Result<Option<Manifest>, String> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let stage = out.with_extension(&id);
    std::fs::create_dir_all(&stage).map_err(|error| error.to_string())?;
    let result = (|| {
        if line(&wanted.folder, &["rev-parse", "--verify", "HEAD"]).is_none() {
            return Err(if git::installed() { UNCOMMITTED } else { git::ABSENT }.into());
        }
        let Some(work) = bundle(wanted, &stage, &id)? else { return Ok(None) };
        manifest.mark = work.tree.clone();
        manifest.work = Some(work);
        let root = std::fs::canonicalize(&wanted.folder).map_err(|error| error.to_string())?;
        for file in worktree::ignored(&wanted.folder, &wanted.copy)? {
            let Ok(real) = std::fs::canonicalize(root.join(&file)) else { continue };
            if !real.starts_with(&root) || !real.is_file() {
                continue;
            }
            let target = stage.join(FILES).join(&file);
            let made = target.parent().map(std::fs::create_dir_all).transpose();
            made.and_then(|_| std::fs::copy(&real, &target))
                .map_err(|error| format!("Could not pack {file}: {error}"))?;
            manifest.files.push(file);
        }
        let bytes = size(&stage, wanted.limit);
        if bytes > wanted.limit {
            return Err(too_large(bytes, wanted.limit));
        }
        let text = serde_json::to_string(&manifest).map_err(|error| error.to_string())?;
        std::fs::write(stage.join(MANIFEST), text).map_err(|error| error.to_string())?;
        std::fs::write(stage.join(NOTES), notes).map_err(|error| error.to_string())?;
        tar(&["-cf".as_ref(), out.as_ref(), "-C".as_ref(), stage.as_ref(), ".".as_ref()])?;
        Ok(Some(manifest))
    })();
    let _ = std::fs::remove_dir_all(&stage);
    result
}

pub struct Package {
    pub folder: PathBuf,
    pub manifest: Manifest,
}

impl Drop for Package {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn of_git(name: &str) -> bool {
    let unseen = |letter: char| {
        letter.is_whitespace()
            || letter.is_control()
            || matches!(letter, '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{206a}'..='\u{206f}' | '\u{feff}')
    };
    let name = name.split(':').next().unwrap_or_default().replace(unseen, "").to_ascii_lowercase();
    matches!(name.trim_end_matches('.'), ".git" | "git~1")
}

fn plain(path: &str) -> bool {
    let fine = |part| matches!(part, Component::Normal(name) if !of_git(&name.to_string_lossy()));
    !path.is_empty() && Path::new(path).components().all(fine)
}

fn commit(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn open(archive: &Path, folder: PathBuf) -> Result<Package, String> {
    let package = Package { folder: folder.clone(), manifest: Manifest::default() };
    extract(archive, &folder)?;
    if [MANIFEST, BUNDLE, FILES, NOTES].iter().any(|name| folder.join(name).is_symlink()) {
        return Err("The package of this work is damaged.".into());
    }
    let text = std::fs::read_to_string(folder.join(MANIFEST)).map_err(|_| "This is not the work of an agent.")?;
    let manifest: Manifest = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    let fine = manifest.work.as_ref().is_none_or(|work| {
        [&work.head, &work.tree].into_iter().all(|text| commit(text))
            && (work.root.is_empty() || commit(&work.root))
            && worktree::good_name(&work.branch)
    });
    if !fine || !manifest.files.iter().all(|file| plain(file)) {
        return Err("The package of this work is damaged.".into());
    }
    let mut package = package;
    package.manifest = manifest;
    Ok(package)
}

impl Package {
    fn notes(&self) -> PathBuf {
        self.folder.join(NOTES)
    }

    pub fn leave_notes(&self, folder: &Path) -> Result<(), String> {
        let _ = std::fs::remove_file(folder.join(LEFT));
        std::fs::copy(self.notes(), folder.join(LEFT)).map(drop).map_err(|error| error.to_string())
    }

    fn bundle(&self) -> String {
        self.folder.join(BUNDLE).to_string_lossy().into_owned()
    }

    pub fn bring(&self, project: &Path) -> Result<String, String> {
        let work = self.manifest.work.as_ref().ok_or("This work has no commits.")?;
        let bundle = self.bundle();
        if git::run(project, &["bundle", "verify", "-q", &bundle]).is_none() {
            let _ = git::run_with(project, &["fetch", "-q", "--all"], &[("GIT_TERMINAL_PROMPT", "0".as_ref())]);
            checked(project, &["bundle", "verify", "-q", &bundle]).map_err(|_| {
                "The project on that computer misses commits this work builds on. Push them or pull there, then move the task again."
                    .to_string()
            })?;
        }
        let refs = refs("work", "*");
        checked(project, &["fetch", "-q", "--no-write-fetch-head", &bundle, &format!("+{refs}:{refs}")])?;
        Ok(work.head.clone())
    }

    pub fn unfold(&self, folder: &Path) -> Result<usize, String> {
        let work = self.manifest.work.as_ref().ok_or("This work has no commits.")?;
        if work.tree != work.head {
            checked(folder, &["read-tree", "-m", "-u", &work.head, &work.tree])?;
            checked(folder, &["reset", "-q"])?;
        }
        for name in
            line(folder, &["for-each-ref", "--format=%(refname)", "refs/nucli/work"]).unwrap_or_default().lines()
        {
            let _ = git::run(folder, &["update-ref", "-d", name]);
        }
        let mut brought = 0;
        let files = std::fs::canonicalize(self.folder.join(FILES)).unwrap_or_default();
        for file in &self.manifest.files {
            let (source, target) = (files.join(file), folder.join(file));
            if std::fs::canonicalize(&source).ok().as_ref() != Some(&source) {
                continue;
            }
            let linked = |part: &Path| !part.as_os_str().is_empty() && folder.join(part).is_symlink();
            if !source.symlink_metadata().is_ok_and(|meta| meta.is_file()) || Path::new(file).ancestors().any(linked) {
                continue;
            }
            let made = target.parent().map(std::fs::create_dir_all).transpose();
            made.and_then(|_| std::fs::copy(&source, &target))
                .map_err(|error| format!("Could not put {file} into the worktree: {error}"))?;
            brought += 1;
        }
        Ok(brought)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Place(PathBuf);

    impl Place {
        fn new() -> Place {
            let folder = std::env::temp_dir().join(format!("nucli-pack-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&folder).unwrap();
            Place(if cfg!(unix) { std::fs::canonicalize(folder).unwrap() } else { folder })
        }

        fn fresh(&self) -> PathBuf {
            self.0.join(uuid::Uuid::new_v4().to_string())
        }

        fn at(&self, path: &str) -> PathBuf {
            self.0.join(path)
        }

        fn repository(&self, name: &str) -> PathBuf {
            let dir = self.at(name);
            std::fs::create_dir_all(&dir).unwrap();
            git(&dir, &["init", "-q", "-b", "main"]);
            write(&dir, "beds.txt", "one\n");
            write(&dir, "old.txt", "old\n");
            write(&dir, ".gitignore", ".env\n");
            save(&dir, "Start");
            dir
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let named = ["-c", "user.name=Sam", "-c", "user.email=sam@example.com", "-c", "commit.gpgsign=false"];
        let args: Vec<&str> = named.into_iter().chain(args.iter().copied()).collect();
        git::run_checked(dir, &args).unwrap().trim().to_string()
    }

    fn write(dir: &Path, file: &str, text: &str) {
        std::fs::write(dir.join(file), text).unwrap();
    }

    fn save(dir: &Path, message: &str) {
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", message]);
    }

    fn read(dir: &Path, file: &str) -> Option<String> {
        std::fs::read_to_string(dir.join(file)).ok()
    }

    fn worked(place: &Place) -> (PathBuf, PathBuf) {
        let project = place.repository("beds");
        let tree = place.at("tree");
        git(&project, &["worktree", "add", "-q", "-b", "rake", &tree.to_string_lossy()]);
        write(&tree, "beds.txt", "one\ntwo\n");
        save(&tree, "Two");
        write(&tree, "beds.txt", "one\ntwo\nthree\n");
        write(&tree, "new.txt", "new\n");
        write(&tree, ".env", "KEY=1\n");
        std::fs::remove_file(tree.join("old.txt")).unwrap();
        (project, tree)
    }

    fn wanted(folder: &Path, known: Vec<String>) -> Wanted {
        Wanted { folder: folder.into(), known, copy: vec![".env".into()], limit: 50000000, unlike: None }
    }

    fn landed(package: &Package, project: &Path, place: &Place) -> PathBuf {
        let start = package.bring(project).unwrap();
        let tree = place.at("there-tree");
        git(project, &["worktree", "add", "-q", "-b", "rake", &tree.to_string_lossy(), &start]);
        assert_eq!(package.unfold(&tree).unwrap(), 1);
        tree
    }

    fn same(tree: &Path) {
        assert_eq!(read(tree, "beds.txt").as_deref(), Some("one\ntwo\nthree\n"));
        assert_eq!(read(tree, "new.txt").as_deref(), Some("new\n"));
        assert_eq!(read(tree, ".env").as_deref(), Some("KEY=1\n"));
        assert_eq!(read(tree, "old.txt"), None);
        assert_eq!(git(tree, &["log", "-1", "--format=%s"]), "Two");
        let state = git(tree, &["status", "--porcelain"]);
        assert!(state.contains("M beds.txt") && state.contains("?? new.txt") && state.contains("D old.txt"), "{state}");
        assert_eq!(git(tree, &["for-each-ref", "refs/nucli"]), "");
    }

    #[test]
    fn work_goes_on_in_a_copy_of_the_project_with_everything_uncommitted() {
        let place = Place::new();
        let (project, tree) = worked(&place);
        let there = place.at("there");
        git(&place.0, &["clone", "-q", &project.to_string_lossy(), &there.to_string_lossy()]);
        git(&there, &["config", "core.autocrlf", "false"]);
        let known = vec![git(&there, &["rev-parse", "HEAD"]), "0".repeat(40)];
        let before = git(&tree, &["status", "--porcelain"]);
        let out = place.at("task.tar");
        let made = make(&wanted(&tree, known), Manifest::default(), "Rake", &out).unwrap().unwrap();
        assert_eq!(git(&tree, &["status", "--porcelain"]), before);
        assert_eq!(git(&tree, &["for-each-ref", "refs/nucli"]), "");
        let package = open(&out, place.fresh()).unwrap();
        assert_eq!(package.manifest, made);
        assert_eq!(std::fs::read_to_string(package.notes()).unwrap(), "Rake");
        same(&landed(&package, &there, &place));
        let again = Wanted { unlike: Some(made.mark), ..wanted(&tree, Vec::new()) };
        assert_eq!(make(&again, Manifest::default(), "", &out).unwrap(), None);
    }

    #[test]
    fn work_without_changes_moves_too_and_a_folder_without_commits_does_not() {
        let place = Place::new();
        let project = place.repository("beds");
        let head = git(&project, &["rev-parse", "HEAD"]);
        let out = place.at("task.tar");
        make(&wanted(&project, vec![head.clone()]), Manifest::default(), "", &out).unwrap().unwrap();
        let there = place.at("there");
        git(&place.0, &["clone", "-q", &project.to_string_lossy(), &there.to_string_lossy()]);
        assert_eq!(open(&out, place.fresh()).unwrap().bring(&there).unwrap(), head);

        let folder = place.at("notes");
        std::fs::create_dir_all(folder.join("deep")).unwrap();
        write(&folder, "deep/plan.md", "Plan\n");
        git(&folder, &["init", "-q"]);
        let refused = make(&wanted(&folder, Vec::new()), Manifest::default(), "", &out);
        assert_eq!(refused, Err(UNCOMMITTED.into()));
    }

    #[test]
    fn large_work_is_refused_before_git_stores_it() {
        let place = Place::new();
        let (project, tree) = worked(&place);
        write(&tree, "film.mp4", &"x".repeat(3000));
        let stored = || git(&project, &["count-objects"]);
        let before = stored();
        let small = Wanted { limit: 2000, ..wanted(&tree, Vec::new()) };
        assert!(make(&small, Manifest::default(), "", &place.at("task.tar")).unwrap_err().contains("larger"));
        assert_eq!(stored(), before);
    }

    #[cfg(unix)]
    #[test]
    fn a_package_with_links_reads_nothing_of_this_computer() {
        use std::os::unix::fs::symlink;
        let place = Place::new();
        let (project, tree) = worked(&place);
        write(&place.0, "secret", "KEY=2\n");
        let out = place.at("task.tar");
        let made = make(&wanted(&tree, Vec::new()), Manifest::default(), "", &out).unwrap().unwrap();
        let forged = |change: &dyn Fn(&Path)| {
            let stage = place.fresh();
            extract(&out, &stage).unwrap();
            change(&stage);
            let bad = place.at("bad.tar");
            tar(&["-cf".as_ref(), bad.as_ref(), "-C".as_ref(), stage.as_ref(), ".".as_ref()]).unwrap();
            open(&bad, place.fresh())
        };
        assert!(
            forged(&|stage| {
                std::fs::remove_file(stage.join(NOTES)).unwrap();
                symlink(place.at("secret"), stage.join(NOTES)).unwrap();
            })
            .is_err()
        );
        let package = forged(&|stage| {
            std::fs::remove_file(stage.join(FILES).join(".env")).unwrap();
            symlink(place.at("secret"), stage.join(FILES).join(".env")).unwrap();
        })
        .unwrap();
        let there = place.at("linked");
        git(&project, &["worktree", "add", "-q", "--detach", &there.to_string_lossy(), &made.work.unwrap().head]);
        assert_eq!((package.unfold(&there).unwrap(), read(&there, ".env")), (0, None));
    }

    #[test]
    fn a_package_names_no_file_of_git() {
        for name in [".git", ".git/config", "sub/.git/config", "sub/.GIT/config", "git~1/config", ".git. /config"] {
            assert!(!plain(name), "{name}");
        }
        assert!(!plain(".g\u{200c}it/config") && !plain(".git::$INDEX_ALLOCATION/config"));
        for name in [".env", ".gitignore", "sub/.github/a.yml", "web.git/notes", "git"] {
            assert!(plain(name), "{name}");
        }
    }

    #[test]
    fn a_damaged_package_is_refused() {
        let place = Place::new();
        for manifest in [
            Manifest { files: vec!["sub/.git/config".into()], ..Default::default() },
            Manifest { files: vec!["../out".into()], ..Default::default() },
            Manifest {
                work: Some(Work { head: "--upload-pack=x".into(), ..Default::default() }),
                ..Default::default()
            },
        ] {
            let stage = place.at("stage");
            std::fs::create_dir_all(&stage).unwrap();
            std::fs::write(stage.join(MANIFEST), serde_json::to_string(&manifest).unwrap()).unwrap();
            let out = place.at("bad.tar");
            tar(&["-cf".as_ref(), out.as_ref(), "-C".as_ref(), stage.as_ref(), ".".as_ref()]).unwrap();
            assert!(open(&out, place.fresh()).is_err());
        }
    }
}
