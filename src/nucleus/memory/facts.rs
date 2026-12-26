use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Datelike, Local};

use super::{Files, INDEX, collect};
use crate::agent_info::frontmatter;
use crate::paths::write_atomic;

#[derive(Clone, Debug, PartialEq)]
pub struct Fact {
    pub file: PathBuf,
    pub title: String,
    pub line: String,
    pub text: String,
    pub modified: SystemTime,
    whole: String,
}

impl Fact {
    fn content(&self) -> (&Path, &str, &str, &str) {
        (&self.file, &self.title, &self.line, &self.whole)
    }

    pub fn draft(&self) -> Draft {
        Draft { title: self.title.clone(), line: self.line.clone(), text: self.text.clone() }
    }
}

pub fn same(one: Option<&Fact>, other: Option<&Fact>) -> bool {
    one.map(Fact::content) == other.map(Fact::content)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub title: String,
    pub line: String,
    pub text: String,
}

#[derive(Debug)]
pub enum Saved {
    Done(Fact),
    Differs(Option<Fact>),
}

#[derive(Clone, Debug)]
pub struct Removed {
    file: PathBuf,
    whole: Vec<u8>,
    modified: SystemTime,
    lines: Vec<(usize, String)>,
}

struct Entry<'a> {
    file: PathBuf,
    title: &'a str,
    line: &'a str,
}

fn entry(line: &str) -> Option<Entry<'_>> {
    let rest = line.trim_start().strip_prefix(['-', '*', '+'])?.trim_start().strip_prefix('[')?;
    let (title, rest) = rest.split_once("](")?;
    let (file, rest) = match rest.strip_prefix('<') {
        Some(rest) => rest.split_once(">)")?,
        None => rest.split_once(')')?,
    };
    let line = rest.trim_start().trim_start_matches(['-', '\u{2013}', '\u{2014}', ':']).trim();
    let file = nucli_core::page::decoded(file.trim());
    Some(Entry { file: file.trim_start_matches("./").into(), title: title.trim(), line })
}

fn link(file: &Path) -> String {
    let parts: Vec<_> = file
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_string_lossy()),
            _ => None,
        })
        .collect();
    let path = parts.join("/");
    if path.contains([' ', '(', ')']) { format!("<{path}>") } else { path }
}

fn index_of(folder: &Path) -> io::Result<String> {
    match fs::read_to_string(folder.join(INDEX)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        read => read,
    }
}

fn body(whole: &str) -> usize {
    let mut lines = whole.split_inclusive('\n');
    let Some(first) = lines.next().filter(|line| line.trim_end() == "---") else { return 0 };
    let mut at = first.len();
    for line in lines {
        at += line.len();
        if line.trim_end() == "---" {
            return whole.len() - whole[at..].trim_start_matches(['\r', '\n']).len();
        }
    }
    0
}

fn words(name: &str) -> String {
    let text = name.replace(['-', '_'], " ");
    let mut chars = text.trim().chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

pub fn bare(line: &str) -> &str {
    line.trim().trim_start_matches(['#', '-', '*', '+', '>', ' '])
}

fn fact(file: PathBuf, modified: SystemTime, whole: String, index: &str) -> Option<Fact> {
    let known = index.lines().filter_map(entry).find(|entry| entry.file == file);
    if whole.trim().is_empty() && known.is_none() {
        return None;
    }
    let text = whole[body(&whole)..].to_string();
    let (name, description) = frontmatter(&whole);
    let title = known.as_ref().map(|known| known.title.to_string()).filter(|title| !title.is_empty());
    let title = title.unwrap_or_else(|| {
        words(&name.unwrap_or_else(|| file.file_stem().unwrap_or_default().to_string_lossy().into_owned()))
    });
    let line = known.map(|known| known.line.to_string()).filter(|line| !line.is_empty());
    let line = line.or(Some(description).filter(|line| !line.is_empty()));
    let line = line.unwrap_or_else(|| text.lines().map(bare).find(|line| !line.is_empty()).unwrap_or_default().into());
    Some(Fact { file, title, line, text, modified, whole })
}

fn current(folder: &Path, file: &Path, index: &str) -> io::Result<Option<Fact>> {
    let path = folder.join(file);
    let whole = match fs::read_to_string(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        read => read?,
    };
    Ok(fact(file.into(), path.metadata()?.modified()?, whole, index))
}

pub fn read(folder: &Path) -> Option<Vec<Fact>> {
    if !folder.is_dir() {
        return None;
    }
    let mut files = Files::new();
    let _ = collect(folder, folder, &mut files);
    let index = index_of(folder).unwrap_or_default();
    let mut facts: Vec<Fact> = files
        .into_keys()
        .filter(|file| file != Path::new(INDEX) && file.extension().is_some_and(|extension| extension == "md"))
        .filter_map(|file| current(folder, &file, &index).ok()?)
        .collect();
    facts.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.title.cmp(&b.title)));
    Some(facts)
}

fn listed(index: &str, file: &Path, title: &str, line: &str) -> String {
    let detail = if line.is_empty() { String::new() } else { format!(" - {line}") };
    let fresh = format!("- [{}]({}){detail}\n", title.replace("](", "] ("), link(file));
    let mut out = String::new();
    let mut placed = false;
    for old in index.split_inclusive('\n') {
        match entry(old).filter(|known| known.file == file && !placed) {
            Some(known) => {
                placed = true;
                if (known.title, known.line) == (title, line) {
                    out.push_str(old);
                } else {
                    out.push_str(&old[..old.len() - old.trim_start().len()]);
                    out.push_str(&fresh);
                }
            }
            None => out.push_str(old),
        }
    }
    if !placed {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&fresh);
    }
    out
}

fn described(head: &str, line: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for old in head.split_inclusive('\n') {
        inside = inside && old.starts_with([' ', '\t']);
        if inside {
            continue;
        }
        if old.starts_with("description:") {
            inside = true;
            out.push_str(&format!("description: {}\n", serde_json::Value::from(line)));
        } else {
            out.push_str(old);
        }
    }
    out
}

fn single(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn save(folder: &Path, file: &Path, seen: Option<&Fact>, old: &Fact, draft: &Draft) -> io::Result<Saved> {
    let index = index_of(folder)?;
    let now = current(folder, file, &index)?;
    if !same(now.as_ref(), seen) {
        return Ok(Saved::Differs(now));
    }
    let base = now.as_ref().unwrap_or(old);
    let title = Some(single(&draft.title)).filter(|title| !title.is_empty()).unwrap_or_else(|| base.title.clone());
    let line = single(&draft.line);
    let head = &base.whole[..body(&base.whole)];
    let head = if line == base.line { head.to_string() } else { described(head, &line) };
    let text = if draft.text == base.text { draft.text.clone() } else { draft.text.trim_end().to_string() + "\n" };
    let whole = head + &text;
    if now.as_ref().is_none_or(|now| now.whole != whole) {
        write_atomic(&folder.join(file), whole.as_bytes())?;
    }
    let next = listed(&index, file, &title, &line);
    if next != index {
        write_atomic(&folder.join(INDEX), next.as_bytes())?;
    }
    current(folder, file, &next)?.map(Saved::Done).ok_or_else(|| io::ErrorKind::NotFound.into())
}

pub fn remove(folder: &Path, file: &Path) -> io::Result<Removed> {
    let path = folder.join(file);
    let whole = fs::read(&path)?;
    let modified = path.metadata()?.modified()?;
    let index = index_of(folder)?;
    let (lines, kept): (Vec<_>, Vec<_>) = index
        .split_inclusive('\n')
        .map(String::from)
        .enumerate()
        .partition(|(_, line)| entry(line).is_some_and(|entry| entry.file == file));
    fs::remove_file(&path)?;
    if !lines.is_empty() {
        let kept: String = kept.into_iter().map(|(_, line)| line).collect();
        if let Err(error) = write_atomic(&folder.join(INDEX), kept.as_bytes()) {
            write_atomic(&path, &whole)?;
            return Err(error);
        }
    }
    Ok(Removed { file: file.into(), whole, modified, lines })
}

pub fn restore(folder: &Path, removed: &Removed) -> io::Result<()> {
    let path = folder.join(&removed.file);
    if path.symlink_metadata().is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    write_atomic(&path, &removed.whole)?;
    let _ = fs::File::options().write(true).open(&path).and_then(|file| file.set_modified(removed.modified));
    let index = index_of(folder)?;
    if removed.lines.is_empty() || index.lines().filter_map(entry).any(|entry| entry.file == removed.file) {
        return Ok(());
    }
    let mut lines: Vec<String> = index.split_inclusive('\n').map(String::from).collect();
    for (at, line) in &removed.lines {
        let at = (*at).min(lines.len());
        if let Some(before) = at.checked_sub(1).and_then(|at| lines.get_mut(at)).filter(|line| !line.ends_with('\n')) {
            before.push('\n');
        }
        let ends = line.ends_with('\n') || at == lines.len();
        lines.insert(at, if ends { line.clone() } else { format!("{line}\n") });
    }
    write_atomic(&folder.join(INDEX), lines.concat().as_bytes())
}

pub fn day(time: SystemTime, now: DateTime<Local>) -> String {
    let (date, today) = (DateTime::<Local>::from(time).date_naive(), now.date_naive());
    match (today - date).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ if date.year() == today.year() => date.format("%b %-d").to_string(),
        _ => date.format("%b %-d %Y").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use chrono::TimeZone;

    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(files: &[(&str, &str)]) -> Folder {
            let folder = Folder(std::env::temp_dir().join(format!("nucleus-facts-{}", uuid::Uuid::new_v4())));
            for (age, (name, text)) in files.iter().enumerate() {
                let path = folder.0.join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, text).unwrap();
                let modified = SystemTime::now() - Duration::from_secs(60 * (age as u64 + 1));
                fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
            }
            folder
        }

        fn text(&self, name: &str) -> String {
            fs::read_to_string(self.0.join(name)).unwrap()
        }

        fn facts(&self) -> Vec<Fact> {
            read(&self.0).unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const TEA: &str =
        "---\nname: green-tea\ndescription: >\n  Long\n  text\nmetadata:\n  type: user\n---\n\nNo sugar.\n";
    const INDEX_TEXT: &str = "# Memory\n\n- [Tea](tea.md) - green\n- [Gone](gone.md) - away\n* [Six beds](<garden/north beds.md>): in rows\n";

    fn garden() -> Folder {
        Folder::new(&[
            ("tea.md", TEA),
            ("garden/north beds.md", "Six rows.\n"),
            ("pond-pump.md", "---\nname: pond-pump\n---\n# Pump\n\nStays off.\n"),
            ("empty.md", "\n"),
            ("notes.txt", "no memory"),
            (INDEX, INDEX_TEXT),
        ])
    }

    fn draft(title: &str, line: &str, text: &str) -> Draft {
        Draft { title: title.into(), line: line.into(), text: text.into() }
    }

    #[test]
    fn reads_titles_lines_and_texts_newest_first() {
        let folder = garden();
        let facts = folder.facts();
        let shown: Vec<_> =
            facts.iter().map(|fact| (fact.title.as_str(), fact.line.as_str(), fact.text.as_str())).collect();
        assert_eq!(
            shown,
            [
                ("Tea", "green", "No sugar.\n"),
                ("Six beds", "in rows", "Six rows.\n"),
                ("Pond pump", "Pump", "# Pump\n\nStays off.\n"),
            ]
        );
        assert!(read(&folder.0.join("missing")).is_none());
    }

    #[test]
    fn saves_the_file_and_its_line() {
        let folder = garden();
        let tea = folder.facts().remove(0);
        let saved =
            save(&folder.0, &tea.file, Some(&tea), &tea, &draft("Tea", "black: \"strong\"", "One sugar.")).unwrap();
        assert!(matches!(saved, Saved::Done(fact) if fact.line == "black: \"strong\"" && fact.text == "One sugar.\n"));
        assert_eq!(
            folder.text("tea.md"),
            "---\nname: green-tea\ndescription: \"black: \\\"strong\\\"\"\nmetadata:\n  type: user\n---\n\nOne sugar.\n"
        );
        assert_eq!(folder.text(INDEX), INDEX_TEXT.replace("- green", "- black: \"strong\""));

        let pump = folder.facts().into_iter().find(|fact| fact.title == "Pond pump").unwrap();
        save(&folder.0, &pump.file, Some(&pump), &pump, &draft(" ", &pump.line, &pump.text)).unwrap();
        assert!(folder.text(INDEX).ends_with("in rows\n- [Pond pump](pond-pump.md) - Pump\n"));
        assert_eq!(folder.text("pond-pump.md"), "---\nname: pond-pump\n---\n# Pump\n\nStays off.\n");
    }

    #[test]
    fn never_saves_over_a_version_nobody_saw() {
        let folder = garden();
        let tea = folder.facts().remove(0);
        let mine = draft("Tea", "green", "Mine.\n");
        fs::write(folder.0.join("tea.md"), TEA.replace("No sugar", "Theirs")).unwrap();
        let Saved::Differs(Some(theirs)) = save(&folder.0, &tea.file, Some(&tea), &tea, &mine).unwrap() else {
            panic!("saved over a changed file");
        };
        assert_eq!((theirs.text.as_str(), folder.text("tea.md").contains("Theirs")), ("Theirs.\n", true));
        assert!(matches!(save(&folder.0, &tea.file, Some(&theirs), &tea, &mine).unwrap(), Saved::Done(_)));
        assert!(folder.text("tea.md").ends_with("\n\nMine.\n"));

        let tea = folder.facts().into_iter().find(|fact| fact.title == "Tea").unwrap();
        remove(&folder.0, &tea.file).unwrap();
        assert!(matches!(save(&folder.0, &tea.file, Some(&tea), &tea, &mine).unwrap(), Saved::Differs(None)));
        assert!(matches!(save(&folder.0, &tea.file, None, &tea, &mine).unwrap(), Saved::Done(_)));
        assert!(folder.text(INDEX).ends_with("- [Tea](tea.md) - green\n"));
    }

    #[test]
    fn puts_a_removed_memory_back_where_it_was() {
        let folder = garden();
        let before = folder.facts();
        for fact in &before {
            let removed = remove(&folder.0, &fact.file).unwrap();
            assert!(!folder.facts().contains(fact));
            assert!(!folder.text(INDEX).contains(&fact.title));
            restore(&folder.0, &removed).unwrap();
            assert_eq!((folder.facts(), folder.text(INDEX).as_str()), (before.clone(), INDEX_TEXT));
            assert!(restore(&folder.0, &removed).is_err());
        }
    }

    #[test]
    fn names_days() {
        let now = Local.with_ymd_and_hms(2031, 3, 2, 0, 30, 0).unwrap();
        let ago = |hours: u64| day(SystemTime::from(now) - Duration::from_secs(hours * 3600), now);
        assert_eq!([ago(0), ago(1), ago(24 * 9), ago(24 * 90)], ["Today", "Yesterday", "Feb 21", "Dec 2 2030"]);
    }
}
