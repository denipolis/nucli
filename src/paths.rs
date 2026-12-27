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

pub fn config_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        if cfg!(test) {
            std::env::temp_dir().join(format!("nucli-test-config-{}", std::process::id()))
        } else if cfg!(windows) {
            dirs::config_dir().unwrap_or_else(home).join(app_name())
        } else {
            let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config"));
            base.join(if DEV { "nucli-dev" } else { "nucli" })
        }
    })
}

pub fn data_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        if cfg!(test) {
            return std::env::temp_dir().join(format!("nucli-test-data-{}", std::process::id()));
        }
        let base = if cfg!(windows) { dirs::data_local_dir() } else { dirs::data_dir() };
        base.unwrap_or_else(home).join(folder_name())
    })
}

pub fn cache_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        if cfg!(test) {
            std::env::temp_dir().join("nucli-test-cache")
        } else if cfg!(windows) {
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
    if crate::uplink::place::is_away(path) {
        return crate::uplink::place::plain(path);
    }
    let text = path.to_string_lossy();
    if cfg!(windows) { slashes(&text) } else { text.into_owned() }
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
