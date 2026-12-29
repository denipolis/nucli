use std::path::{Path, PathBuf};

use gpui::App;

use crate::settings::SettingsError;
use crate::store::{self, Workspace};

pub const CLOSED: &str = "Only projects that are open and shared on this computer open on another device.";

pub const GONE: &str = "This project is not open on its computer.";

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

pub fn withheld(path: &Path, cx: &App) -> bool {
    withheld_in(store::store(cx).read(cx), path, cx)
}

pub fn withheld_in(store: &store::Store, path: &Path, cx: &App) -> bool {
    let open = store.workspace_of_project(path).and_then(|state| Some((state, state.project(path)?)));
    match open {
        Some((state, project)) => !super::project_on(state, project, cx),
        None => store.marks.get(path) == Some(&false),
    }
}

pub fn withheld_projects(cx: &App) -> Vec<PathBuf> {
    let store = store::store(cx).read(cx);
    let open = store.workspaces.iter().flat_map(|state| &state.projects).map(|project| &project.path);
    open.chain(store.marks.keys()).filter(|path| withheld(path, cx)).cloned().collect()
}

pub fn reason(workspace: Option<&Workspace>, project: Option<bool>) -> Option<&'static str> {
    match () {
        _ if workspace.is_some_and(|state| state.uplink == Some(false)) => Some("its workspace is off"),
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
}
