use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use alacritty_terminal::index::Point;
pub use nucli_core::links::{has_target, is_address, located, split_position, tokens};
use nucli_core::quoted::unquote;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Target {
    Url(String),
    File(PathBuf, Option<usize>),
    Folder(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub start: Point,
    pub end: Point,
    pub target: Target,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    File,
    Folder,
}

pub fn on_disk(path: &Path) -> Option<Kind> {
    let found = std::fs::metadata(path).ok()?;
    match (found.is_dir(), found.is_file()) {
        (true, _) => Some(Kind::Folder),
        (_, true) => Some(Kind::File),
        _ => None,
    }
}

#[derive(Default)]
pub struct Disk(RefCell<HashMap<PathBuf, Option<Kind>>>);

impl Disk {
    pub fn kind(&self, path: &Path) -> Option<Kind> {
        if let Some(known) = self.0.borrow().get(path) {
            return *known;
        }
        let folder = |parent: &Path| parent.as_os_str().is_empty() || self.kind(parent) == Some(Kind::Folder);
        let found = path.parent().is_none_or(folder).then(|| on_disk(path)).flatten();
        self.0.borrow_mut().insert(path.to_path_buf(), found);
        found
    }
}

pub fn listed(root: &Path, files: &HashSet<String>, path: &Path) -> Option<Kind> {
    let relative = path.strip_prefix(root).ok()?.to_str()?.replace('\\', "/");
    match files.contains(&relative) {
        true => Some(Kind::File),
        false => files.contains(&format!("{relative}/")).then_some(Kind::Folder),
    }
}

pub fn url(token: &str) -> Option<Target> {
    is_address(token).then(|| Target::Url(token.to_string()))
}

pub fn classify(token: &str, cwd: &Path, project: &Path) -> Option<Target> {
    find(token, cwd, project, &on_disk)
}

pub fn find(token: &str, cwd: &Path, project: &Path, kind: &dyn Fn(&Path) -> Option<Kind>) -> Option<Target> {
    if let Some(url) = url(token) {
        return Some(url);
    }
    let token = &unquote(token).replace("\\ ", " ");
    let token = token.strip_prefix("file://").or_else(|| token.strip_prefix('@')).unwrap_or(token);
    let (path, line) = split_position(token);
    if !path.contains(char::is_alphanumeric) {
        return None;
    }
    let path = path.trim_start_matches("./");
    let path = match path.trim_end_matches(['/', '\\']) {
        drive if drive.ends_with(':') => path,
        path => path,
    };
    let is_file = |path: &Path| kind(path) == Some(Kind::File);
    let path = path
        .strip_prefix("a/")
        .or_else(|| path.strip_prefix("b/"))
        .filter(|rest| !is_file(&cwd.join(path)) && is_file(&cwd.join(rest)))
        .unwrap_or(path);
    let expanded = crate::paths::expand(path);
    let candidates =
        if expanded.is_absolute() { vec![expanded] } else { vec![cwd.join(&expanded), project.join(&expanded)] };
    candidates.into_iter().filter(|candidate| candidate.has_root()).find_map(|candidate| {
        Some(match kind(&candidate)? {
            Kind::File => Target::File(candidate, line),
            Kind::Folder => Target::Folder(candidate),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_targets() {
        let dir = std::env::temp_dir().join(format!("nucli-links-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.rs"), "x").unwrap();
        let cwd = dir.as_path();
        let other = Path::new("/nonexistent");
        assert_eq!(classify("https://a.io", cwd, other), Some(Target::Url("https://a.io".into())));
        assert_eq!(classify("ftp://192.0.2.10/a.png and b.png", cwd, other), None);
        assert_eq!(classify("a.rs:12:4", cwd, other), Some(Target::File(dir.join("a.rs"), Some(12))));
        assert_eq!(classify("a.rs", other, cwd), Some(Target::File(dir.join("a.rs"), None)));
        assert_eq!(classify("@a.rs:3", cwd, other), Some(Target::File(dir.join("a.rs"), Some(3))));
        assert_eq!(classify("missing.rs", cwd, other), None);
        std::fs::write(dir.join("a b.mp4"), "x").unwrap();
        let quoted = format!("'{}'", dir.join("a b.mp4").display());
        assert_eq!(classify(&quoted, other, other), Some(Target::File(dir.join("a b.mp4"), None)));
        assert_eq!(classify("a\\ b.mp4", cwd, other), Some(Target::File(dir.join("a b.mp4"), None)));
        assert_eq!(classify("a.rs:4-5", cwd, other), Some(Target::File(dir.join("a.rs"), Some(4))));
        std::fs::create_dir_all(dir.join("Garden Plans")).unwrap();
        assert_eq!(classify("./Garden Plans/", cwd, other), Some(Target::Folder(dir.join("Garden Plans"))));
        let disk = Disk::default();
        let text = "from Garden Plans/ or Garden Plans/north.md or a b.mp4, not Garden/ nor ../";
        let found = located(text, None, &|token| find(token, cwd, other, &|path| disk.kind(path)));
        let found: Vec<&str> = found.into_iter().map(|(_, token, _)| token).collect();
        assert_eq!(found, ["Garden Plans/", "a b.mp4"]);
    }

    #[test]
    fn finds_files_another_computer_lists() {
        let (root, cwd) = (Path::new("/host/project"), Path::new("/host/project/src"));
        let files = ["src/util.rs".to_string(), "src/".to_string()].into();
        let known = |path: &Path| listed(root, &files, path);
        let file = Some(Target::File(PathBuf::from("/host/project/src/util.rs"), Some(3)));
        assert_eq!(find("util.rs:3", cwd, root, &known), file);
        assert_eq!(find("src/util.rs:3", root, root, &known), file);
        assert_eq!(find("b/src/util.rs:3", root, root, &known), file);
        assert_eq!(find("src/main.rs", root, root, &known), None);
        assert_eq!(find("src/", root, root, &known), Some(Target::Folder(cwd.to_path_buf())));
        assert_eq!(find("/host/other/util.rs", root, root, &known), None);
    }
}
