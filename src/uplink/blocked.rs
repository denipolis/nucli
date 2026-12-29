use std::path::Path;

use gpui::{App, Context, InteractiveElement, Stateful};

use super::wire::Key;
use super::{computers, remote_actions};
use crate::window::WorkspaceView;
use crate::{actions, commands};

const KEYS: [&str; 24] = [
    "delete_workspace",
    "rename_workspace",
    "toggle_keep_awake",
    "previous_nucleus_conversation",
    "nucleus_memory",
    "project_settings",
    "browse_folder",
    "new_shell",
    "new_agent",
    "new_shell_picker",
    "new_agent_picker",
    "new_tab_picker",
    "new_tab_without_project",
    "new_terminal",
    "split_right",
    "split_down",
    "rename_tab",
    "move_out_of_project",
    "ask_nucleus",
    "restart_nucleus",
    "new_nucleus_conversation",
    "choose_nucleus_agent",
    "new_nucleus_note",
    "nucleus_item_actions",
];

pub fn reason(view: &WorkspaceView, command: &str, cx: &App) -> Option<String> {
    let host = || remote_actions::host(&view.workspace, cx).map(|key| Owner { name: name(&key, cx), key, away: None });
    let owner = |path: &Path| owner(view, path, cx);
    let tab = || {
        let session = crate::nucleus_view::shown_session(view, cx)?;
        let project = view.state(cx).and_then(|state| state.project_of(&session.read(cx).id));
        let remote = session.read(cx).remote.as_ref()?;
        let placed = project.filter(|project| !project.is_scratch()).and_then(|project| owner(&project.path));
        let there = || Owner {
            name: remote.computer.clone().unwrap_or_else(|| name(&remote.key, cx)),
            key: remote.key,
            away: None,
        };
        Some(placed.unwrap_or_else(there))
    };
    match command {
        "delete_workspace" | "previous_nucleus_conversation" | "nucleus_memory" => host().map(|host| host.only()),
        "project_settings" => owner(&actions::current_target(view, cx)).map(|owner| owner.only()),
        "browse_folder" => {
            crate::file_view::active_editor(view, cx)?;
            owner(&view.current_project_path(cx)?).map(|owner| owner.only())
        }
        "toggle_keep_awake" => {
            let host = host()?;
            let catalog = remote_actions::catalog(&host.key, cx);
            host.closed(cx)
                .or_else(|| catalog?.keep_awake.is_none().then(|| format!("{} does not offer it", host.name)))
        }
        "new_shell" | "new_agent" | "new_shell_picker" | "new_agent_picker" | "new_tab_picker" => {
            owner(&actions::current_target(view, cx))?.closed(cx)
        }
        "new_tab_without_project" => owner(Path::new(""))?.closed(cx),
        "new_terminal" => owner(&crate::panel::panel_target(view, cx))?.closed(cx),
        "split_right" | "split_down" if view.file_shown(cx) => None,
        "clear" | "paste" if view.file_shown(cx) => None,
        "split_right" | "split_down" | "rename_tab" | "move_out_of_project" | "clear" | "paste" => tab()?.closed(cx),
        "rename_workspace"
        | "ask_nucleus"
        | "restart_nucleus"
        | "new_nucleus_conversation"
        | "choose_nucleus_agent"
        | "new_nucleus_note"
        | "nucleus_item_actions" => host()?.closed(cx),
        _ => None,
    }
}

struct Owner {
    key: Key,
    name: String,
    away: Option<String>,
}

fn owner(view: &WorkspaceView, path: &Path, cx: &App) -> Option<Owner> {
    let (key, _) = remote_actions::owner(&view.workspace, path, cx)?;
    let project = view.state(cx).and_then(|state| state.project(path));
    let name = project.and_then(|project| project.computer.clone()).unwrap_or_else(|| name(&key, cx));
    let away = remote_actions::catalog(&key, cx).and_then(|_| computers::absent(&view.workspace, path, cx));
    Some(Owner { key, name, away })
}

impl Owner {
    fn only(&self) -> String {
        format!("only in Nucli on {}", self.name)
    }

    fn closed(&self, cx: &App) -> Option<String> {
        match remote_actions::catalog(&self.key, cx) {
            None => Some(format!("{} is offline", name(&self.key, cx))),
            Some(catalog) if !catalog.control => Some(format!("this computer only watches {}", name(&self.key, cx))),
            Some(_) => self.away.clone(),
        }
    }
}

fn name(key: &Key, cx: &App) -> String {
    super::uplink(cx).map(|uplink| uplink.read(cx).device_name(key)).unwrap_or_default()
}

pub fn guard(root: Stateful<gpui::Div>, cx: &mut Context<WorkspaceView>) -> Stateful<gpui::Div> {
    KEYS.iter().filter_map(|name| commands::find(name)).fold(root, |root, command| {
        let listener = cx.listener(move |view, _: &dyn gpui::Action, _, cx| match reason(view, command.name, cx) {
            Some(reason) => {
                let title = format!("{} is not possible here", command.title.trim_end_matches('…'));
                actions::alert(
                    &view.workspace,
                    &title,
                    format!("{}.", crate::ui::title(reason.trim_end_matches('.'))),
                    cx,
                );
            }
            None => cx.propagate(),
        });
        root.on_boxed_action(&*(command.action)(), listener)
    })
}
