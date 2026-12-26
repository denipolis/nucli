use std::path::{Path, PathBuf};

use alacritty_terminal::index::Point;
use nucli_core::quoted::{self, unquote};

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Url(String),
    File(PathBuf, Option<usize>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub start: Point,
    pub end: Point,
    pub target: Target,
}

fn is_boundary(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '|' | '\0')
}

pub fn token_at(line: &[char], column: usize) -> Option<(usize, usize, String)> {
    if column >= line.len() || is_boundary(line[column]) {
        return None;
    }
    let mut start = column;
    while start > 0 && !is_boundary(line[start - 1]) {
        start -= 1;
    }
    let mut end = column;
    while end + 1 < line.len() && !is_boundary(line[end + 1]) {
        end += 1;
    }
    while start < end && matches!(line[start], '(' | '[' | '{') {
        start += 1;
    }
    while end > start && matches!(line[end], ')' | ']' | '}' | '.' | ',' | ';' | ':' | '!' | '?' | '…') {
        end -= 1;
    }
    if column < start || column > end {
        return None;
    }
    Some((start, end, line[start..=end].iter().collect()))
}

pub fn tokens(text: &str) -> Vec<(std::ops::Range<usize>, &str)> {
    let mut found = Vec::new();
    let mut start = None;
    let mut quoted = 0;
    for (index, character) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        if index < quoted {
            continue;
        }
        if let (None, Some(length)) = (start, quoted::path(&text[index..])) {
            quoted = index + length;
            found.push((index..quoted, &text[index..quoted]));
            continue;
        }
        match (start, is_boundary(character)) {
            (None, false) => start = Some(index),
            (Some(from), true) => {
                let token = &text[from..index];
                let trimmed = token.trim_start_matches(['(', '[', '{']);
                let begin = from + token.len() - trimmed.len();
                let trimmed = trimmed.trim_end_matches([')', ']', '}', '.', ',', ';', ':', '!', '?']);
                if !trimmed.is_empty() {
                    found.push((begin..begin + trimmed.len(), trimmed));
                }
                start = None;
            }
            _ => {}
        }
    }
    found
}

pub fn might_be_target(token: &str) -> bool {
    if ["http://", "https://", "file://"].iter().any(|scheme| token.starts_with(scheme)) {
        return true;
    }
    let (path, _) = split_position(token);
    let name = path.rsplit('/').next().unwrap_or(path);
    let extension = name.rsplit_once('.');
    let named = extension.is_some_and(|(stem, extension)| {
        !stem.is_empty() && extension.len() <= 10 && extension.chars().any(|character| character.is_ascii_alphabetic())
    });
    (path.contains('/') && path.len() > 1 && !path.contains("://")) || named
}

pub fn split_position(token: &str) -> (&str, Option<usize>) {
    let mut path = token;
    let mut numbers = Vec::new();
    while let Some((head, tail)) = path.rsplit_once(':') {
        match tail.parse::<usize>() {
            Ok(number) if numbers.len() < 2 => {
                numbers.push(number);
                path = head;
            }
            _ => break,
        }
    }
    (path, numbers.last().copied())
}

pub fn classify(token: &str, cwd: &Path, project: &Path) -> Option<Target> {
    find(token, cwd, project, &|path| path.is_file())
}

pub fn find(token: &str, cwd: &Path, project: &Path, is_file: &dyn Fn(&Path) -> bool) -> Option<Target> {
    for scheme in ["http://", "https://", "ftp://", "mailto:"] {
        if token.starts_with(scheme) {
            return Some(Target::Url(token.to_string()));
        }
    }
    let token = &unquote(token);
    let token = token.strip_prefix("file://").or_else(|| token.strip_prefix('@')).unwrap_or(token);
    let (path, line) = split_position(token);
    if path.is_empty() {
        return None;
    }
    let path = path
        .strip_prefix("a/")
        .or_else(|| path.strip_prefix("b/"))
        .filter(|rest| !is_file(&cwd.join(path)) && is_file(&cwd.join(rest)))
        .unwrap_or(path);
    let expanded = crate::paths::expand(path);
    let candidates =
        if expanded.is_absolute() { vec![expanded] } else { vec![cwd.join(&expanded), project.join(&expanded)] };
    candidates.into_iter().find(|candidate| is_file(candidate)).map(|file| Target::File(file, line))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(text: &str) -> Vec<char> {
        text.chars().collect()
    }

    #[test]
    fn finds_tokens() {
        let line = chars("see (https://a.io/x). next");
        assert_eq!(token_at(&line, 8).map(|token| token.2), Some("https://a.io/x".to_string()));
        assert_eq!(token_at(&line, 3), None);
        assert_eq!(token_at(&line, 22).map(|token| token.2), Some("next".to_string()));
        assert_eq!(
            token_at(&chars("at src/main.rs:12:4,"), 5).map(|token| token.2),
            Some("src/main.rs:12:4".to_string())
        );
    }

    #[test]
    fn splits_text_into_tokens() {
        let text = "see `src/a.rs:3`, (https://x.io/y). and e.g. 1.2 done";
        let found: Vec<&str> = tokens(text).into_iter().map(|(_, token)| token).collect();
        assert_eq!(found, ["see", "src/a.rs:3", "https://x.io/y", "and", "e.g", "1.2", "done"]);
        let text = "look at it\n\n'/tmp/a b/tour.mp4' '/tmp/c.mp4'";
        let found: Vec<&str> = tokens(text).into_iter().map(|(_, token)| token).collect();
        assert_eq!(found, ["look", "at", "it", "'/tmp/a b/tour.mp4'", "/tmp/c.mp4"]);
        assert!(might_be_target(found[3]));
        let (range, token) = tokens("» héllo src/b.rs").pop().unwrap();
        assert_eq!(&"» héllo src/b.rs"[range], token);
        assert!(might_be_target("src/a.rs:3"));
        assert!(might_be_target("README.md"));
        assert!(might_be_target("https://x.io/y"));
        assert!(!might_be_target("1.2"));
        assert!(!might_be_target("and"));
        assert!(!might_be_target("/"));
    }

    #[test]
    fn classifies_targets() {
        let dir = std::env::temp_dir().join("nucli-links-test");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.rs"), "x").unwrap();
        let cwd = dir.as_path();
        let other = Path::new("/nonexistent");
        assert_eq!(classify("https://a.io", cwd, other), Some(Target::Url("https://a.io".into())));
        assert_eq!(classify("a.rs:12:4", cwd, other), Some(Target::File(dir.join("a.rs"), Some(12))));
        assert_eq!(classify("a.rs", other, cwd), Some(Target::File(dir.join("a.rs"), None)));
        assert_eq!(classify("@a.rs:3", cwd, other), Some(Target::File(dir.join("a.rs"), Some(3))));
        assert_eq!(classify("missing.rs", cwd, other), None);
        std::fs::write(dir.join("a b.mp4"), "x").unwrap();
        let quoted = format!("'{}'", dir.join("a b.mp4").display());
        assert_eq!(classify(&quoted, other, other), Some(Target::File(dir.join("a b.mp4"), None)));
    }

    #[test]
    fn finds_files_another_computer_lists() {
        let (root, cwd) = (Path::new("/host/project"), Path::new("/host/project/src"));
        let known = |path: &Path| path == Path::new("/host/project/src/util.rs");
        let file = Some(Target::File(PathBuf::from("/host/project/src/util.rs"), Some(3)));
        assert_eq!(find("util.rs:3", cwd, root, &known), file);
        assert_eq!(find("src/util.rs:3", root, root, &known), file);
        assert_eq!(find("b/src/util.rs:3", root, root, &known), file);
        assert_eq!(find("src/main.rs", root, root, &known), None);
    }
}
