use std::path::{Path, PathBuf};

use gpui::App;

use crate::paths;
use crate::settings::{self, SettingsError};
use crate::store::Workspace;

pub const HIDDEN: &str = "This folder is not available to other devices.";

pub fn unread(cx: &App) -> bool {
    cx.try_global::<SettingsError>().is_some_and(|error| {
        error.unreadable.is_some()
            || error.faults.iter().any(|fault| fault.path.first().is_some_and(|name| name == "uplink"))
    })
}

pub fn shares(marks: impl IntoIterator<Item = Option<bool>>, default: bool) -> bool {
    let marks: Vec<bool> = marks.into_iter().flatten().collect();
    marks.iter().all(|on| *on) && (default || !marks.is_empty())
}

fn real(path: &Path) -> PathBuf {
    let known = path.ancestors().find_map(|up| Some((up, up.canonicalize().ok()?)));
    known.map_or_else(|| path.into(), |(up, real)| real.join(path.strip_prefix(up).unwrap_or(Path::new(""))))
}

pub fn inside(path: &Path, folders: &[String]) -> bool {
    let mut folders = folders.iter().filter(|folder| !folder.trim().is_empty()).peekable();
    if folders.peek().is_none() || path.as_os_str().is_empty() {
        return false;
    }
    let path = real(path);
    folders.any(|folder| path.starts_with(real(&paths::expand(folder))))
}

pub fn is_private(path: &Path, cx: &App) -> bool {
    inside(path, &settings::get(cx).uplink.private_folders)
}

pub fn reason(
    workspace: Option<&Workspace>,
    path: Option<&Path>,
    project: Option<bool>,
    cx: &App,
) -> Option<&'static str> {
    match () {
        _ if workspace.is_some_and(|state| state.uplink == Some(false)) => Some("its workspace is off"),
        _ if path.is_some_and(|path| is_private(path, cx)) => Some("in a private folder"),
        _ if project == Some(false) => Some("its project is off"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_counts_for_everything_below() {
        for default in [true, false] {
            assert!(!shares([Some(false), Some(true), Some(true)], default));
            assert!(!shares([None, Some(true), Some(false)], default));
            assert!(shares([None, Some(true), None], default));
            assert_eq!(shares([None, None, None], default), default);
        }
    }

    #[test]
    fn a_folder_is_private_with_everything_in_it_whatever_path_leads_there() {
        let base = std::env::temp_dir().join(format!("nucli-private-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(base.join("work/shop")).unwrap();
        std::fs::create_dir_all(base.join("workshop")).unwrap();
        let folders = [base.join("work").to_string_lossy().into_owned(), " ".into()];
        for path in ["work", "work/shop", "work/later/on"] {
            assert!(inside(&base.join(path), &folders), "{path}");
        }
        for path in ["", "workshop", "other"] {
            assert!(!inside(&base.join(path), &folders), "{path}");
        }
        assert!(!inside(&base.join("work"), &[]) && !inside(Path::new(""), &folders));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.join("work/shop"), base.join("link")).unwrap();
            assert!(inside(&base.join("link"), &folders) && inside(&base.join("link/new"), &folders));
        }
        #[cfg(target_os = "macos")]
        assert!(inside(&base.join("WORK/shop"), &folders));
        let _ = std::fs::remove_dir_all(base);
    }
}
