pub mod facts;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::agents::{AgentKind, AgentProfile};
use crate::history;

pub const INDEX: &str = "MEMORY.md";

type Files = BTreeMap<PathBuf, Vec<(SystemTime, PathBuf)>>;

pub fn folder(nucleus: &Path) -> PathBuf {
    nucleus.join("memory")
}

pub fn prepare(nucleus: &Path, profiles: &[AgentProfile]) -> io::Result<()> {
    let target = folder(nucleus);
    if target.symlink_metadata().is_ok() {
        return Ok(());
    }
    let sources: BTreeSet<PathBuf> = profiles
        .iter()
        .filter(|profile| profile.kind() == Some(AgentKind::Claude))
        .filter_map(|profile| Some(folder(&history::claude_project_dir(&profile.data_dir()?, nucleus))))
        .filter(|source| source.is_dir())
        .collect();
    let mut found = Files::new();
    for source in &sources {
        collect(source, source, &mut found)?;
    }
    let draft = nucleus.join(".memory");
    fs::create_dir_all(&draft)?;
    for (name, mut copies) in found {
        copies.sort_by(|a, b| b.cmp(a));
        let (modified, newest) = &copies[0];
        let path = draft.join(&name);
        fs::create_dir_all(path.parent().unwrap_or(&draft))?;
        if name == Path::new(INDEX) && copies.len() > 1 {
            fs::write(&path, merged(&copies)?)?;
        } else {
            fs::copy(newest, &path)?;
        }
        let _ = fs::File::options().write(true).open(&path).and_then(|file| file.set_modified(*modified));
    }
    fs::rename(draft, target)
}

fn collect(root: &Path, dir: &Path, found: &mut Files) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            collect(root, &path, found)?;
        } else if let Ok(meta) = path.metadata()
            && meta.is_file()
            && let Ok(name) = path.strip_prefix(root)
        {
            found.entry(name.into()).or_default().push((meta.modified()?, path));
        }
    }
    Ok(())
}

fn merged(copies: &[(SystemTime, PathBuf)]) -> io::Result<String> {
    let mut lines: Vec<String> = Vec::new();
    for (_, path) in copies {
        for line in fs::read_to_string(path)?.lines() {
            if line.trim().is_empty() || !lines.iter().any(|known| known == line) {
                lines.push(line.into());
            }
        }
    }
    Ok(lines.join("\n") + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("nucleus-memory-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(root.join("nucleus")).unwrap();
            Self(root)
        }

        fn nucleus(&self) -> PathBuf {
            self.0.join("nucleus")
        }

        fn profile(&self, name: &str) -> AgentProfile {
            AgentProfile {
                executable: "claude".into(),
                config_dir: self.0.join(name).to_string_lossy().into_owned(),
                ..Default::default()
            }
        }

        fn old(&self, profile: &str, name: &str, text: &str, age: u64) -> PathBuf {
            let path = folder(&history::claude_project_dir(&self.0.join(profile), &self.nucleus())).join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            let modified = SystemTime::now() - Duration::from_secs(age);
            fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
            path
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(folder(&self.nucleus()).join(name)).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn copies_the_memories_of_claude_once() {
        let test = Fixture::new();
        let index = test.old("home", INDEX, "- [Tea](tea.md) - green\n", 60);
        test.old("home", "tea.md", "Green tea.\n", 7200);
        test.old("home", "garden/beds.md", "Six rows.\n", 60);
        let profiles = [test.profile("home"), test.profile("home"), test.profile("unused")];
        prepare(&test.nucleus(), &profiles).unwrap();
        assert_eq!(test.read(INDEX), "- [Tea](tea.md) - green\n");
        assert_eq!(test.read("tea.md"), "Green tea.\n");
        assert_eq!(test.read("garden/beds.md"), "Six rows.\n");
        let copied = folder(&test.nucleus()).join("tea.md").metadata().unwrap().modified().unwrap();
        assert!(copied.elapsed().unwrap() > Duration::from_secs(7000));
        assert!(index.is_file() && !test.nucleus().join(".memory").exists());

        fs::write(folder(&test.nucleus()).join("tea.md"), "Black tea.\n").unwrap();
        fs::remove_file(folder(&test.nucleus()).join("garden/beds.md")).unwrap();
        test.old("home", "tea.md", "White tea.\n", 0);
        prepare(&test.nucleus(), &profiles).unwrap();
        assert_eq!(test.read("tea.md"), "Black tea.\n");
        assert!(!folder(&test.nucleus()).join("garden/beds.md").exists());
    }

    #[test]
    fn joins_the_memories_of_several_profiles() {
        let test = Fixture::new();
        test.old("first", INDEX, "# Memory\n\n- [Tea](tea.md) - green\n- [Beds](beds.md) - six rows\n", 600);
        test.old("first", "tea.md", "Green tea.\n", 600);
        test.old("first", "beds.md", "Six rows.\n", 600);
        test.old("second", INDEX, "# Memory\n\n- [Tea](tea.md) - green\n- [Fence](fence.md) - painted\n", 60);
        test.old("second", "tea.md", "Green tea, no sugar.\n", 60);
        test.old("second", "fence.md", "Painted.\n", 60);
        prepare(&test.nucleus(), &[test.profile("first"), test.profile("second")]).unwrap();
        let index = test.read(INDEX);
        assert!(index.starts_with("# Memory\n\n- [Tea](tea.md) - green\n- [Fence](fence.md) - painted\n"), "{index}");
        assert!(index.ends_with("- [Beds](beds.md) - six rows\n"), "{index}");
        assert_eq!(index.matches("tea.md").count(), 1);
        assert_eq!(test.read("tea.md"), "Green tea, no sugar.\n");
        assert_eq!((test.read("beds.md"), test.read("fence.md")), ("Six rows.\n".into(), "Painted.\n".into()));
    }

    #[test]
    fn starts_empty_without_older_memories() {
        let test = Fixture::new();
        let codex = AgentProfile { executable: "codex".into(), ..Default::default() };
        prepare(&test.nucleus(), &[codex]).unwrap();
        assert_eq!(fs::read_dir(folder(&test.nucleus())).unwrap().count(), 0);
    }
}
