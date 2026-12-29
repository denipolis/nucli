use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const DEV: bool = cfg!(debug_assertions);

pub fn app_name() -> &'static str {
    if DEV { "Nucli Dev" } else { "Nucli" }
}

fn folder_name() -> &'static str {
    if cfg!(target_os = "linux") { if DEV { "nucli-dev" } else { "nucli" } } else { app_name() }
}

pub fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

fn of_this_test(name: &'static str) -> &'static Path {
    thread_local! {
        static FOLDERS: RefCell<HashMap<&'static str, &'static Path>> = RefCell::default();
    }
    FOLDERS.with_borrow_mut(|folders| {
        *folders.entry(name).or_insert_with(|| {
            let folder = std::env::temp_dir().join("nucli-tests").join(uuid::Uuid::new_v4().to_string());
            Box::leak(folder.join(name).into_boxed_path())
        })
    })
}

pub fn config_dir() -> &'static Path {
    if cfg!(test) {
        return of_this_test("config");
    }
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        if cfg!(windows) {
            dirs::config_dir().unwrap_or_else(home).join(app_name())
        } else {
            let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config"));
            base.join(if DEV { "nucli-dev" } else { "nucli" })
        }
    })
}

pub fn data_dir() -> &'static Path {
    if cfg!(test) {
        return of_this_test("data");
    }
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let base = if cfg!(windows) { dirs::data_local_dir() } else { dirs::data_dir() };
        base.unwrap_or_else(home).join(folder_name())
    })
}

pub fn cache_dir() -> &'static Path {
    if cfg!(test) {
        return of_this_test("cache");
    }
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        if cfg!(windows) {
            data_dir().join("cache")
        } else {
            dirs::cache_dir().unwrap_or_else(home).join(folder_name())
        }
    })
}

pub fn settings_file() -> PathBuf {
    config_dir().join("settings.json")
}

pub fn themes_dir() -> PathBuf {
    config_dir().join("themes")
}

pub fn keybindings_file() -> PathBuf {
    config_dir().join("keybindings.json")
}

pub fn state_file() -> PathBuf {
    data_dir().join("state.json")
}

pub fn scrollback_dir() -> PathBuf {
    data_dir().join("restore")
}

pub fn display(path: &Path) -> String {
    if crate::uplink::place::is_away(path) {
        return crate::uplink::place::short(path);
    }
    let home = home();
    match path.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        Err(_) => path.display().to_string(),
    }
}

pub fn text(path: &Path) -> String {
    let text = crate::uplink::place::plain(path);
    if cfg!(windows) && !crate::uplink::place::is_away(path) { slashes(&text) } else { text }
}

fn slashes(text: &str) -> String {
    if text.starts_with('/') { text.replace('\\', "/") } else { text.to_string() }
}

pub fn expand(path: &str) -> PathBuf {
    let home = home();
    let home = home.to_string_lossy();
    let expanded = path.replace("${HOME}", &home).replace("$HOME", &home);
    match expanded.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') || rest.starts_with('\\') => {
            PathBuf::from(format!("{home}{rest}"))
        }
        _ => PathBuf::from(expanded),
    }
}

pub fn write_atomic(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let path = &path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("tmp");
    let mut file = std::fs::File::create(&temp)?;
    if let Ok(known) = std::fs::metadata(path) {
        file.set_permissions(known.permissions())?;
    }
    file.write_all(contents)?;
    drop(file);
    std::fs::rename(&temp, path)
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn tests_never_reach_the_folders_of_the_user() {
        for folder in [config_dir(), data_dir(), cache_dir()] {
            assert!(folder.starts_with(std::env::temp_dir()), "{}", folder.display());
        }
    }

    #[test]
    fn each_test_has_folders_of_its_own() {
        let folders = || [config_dir(), data_dir(), cache_dir()];
        let others = std::thread::spawn(folders).join().unwrap();
        assert_eq!(folders(), folders());
        assert!(folders().iter().all(|folder| !others.contains(folder)));
    }

    #[test]
    fn a_path_of_a_unix_computer_keeps_its_slashes_on_windows() {
        assert_eq!(slashes("/home/sam/web\\src/main.rs"), "/home/sam/web/src/main.rs");
        assert_eq!(slashes("C:\\web\\main.rs"), "C:\\web\\main.rs");
    }

    #[test]
    fn keeps_who_may_read_a_file() {
        let file = std::env::temp_dir().join(format!("nucli-private-{}.json", std::process::id()));
        std::fs::write(&file, "{}").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        write_atomic(&file, b"{\"a\": 1}").unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read(&file).unwrap(), b"{\"a\": 1}");
        std::fs::remove_file(file).unwrap();
    }
}
