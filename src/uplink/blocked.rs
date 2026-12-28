use gpui::{App, Context, InteractiveElement, Stateful};

use super::remote_actions;
use super::wire::Key;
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
    let host = || remote_actions::host(&view.workspace, cx);
    let owner = |path: &std::path::Path| remote_actions::owner(&view.workspace, path, cx).map(|(key, _)| key);
    let tab = || Some(crate::nucleus_view::shown_session(view, cx)?.read(cx).remote.as_ref()?.key);
    match command {
        "delete_workspace" | "previous_nucleus_conversation" | "nucleus_memory" => host().map(|key| only(&key, cx)),
        "project_settings" => owner(&actions::current_target(view, cx)).map(|key| only(&key, cx)),
        "browse_folder" => match &crate::file_view::active_editor(view, cx)?.read(cx).backend {
            crate::backend::Backend::Remote { key, .. } => Some(only(key, cx)),
            crate::backend::Backend::Local(_) => None,
        },
        "toggle_keep_awake" => {
            let key = host()?;
            let catalog = remote_actions::catalog(&key, cx);
            closed(&key, cx)
                .or_else(|| catalog?.keep_awake.is_none().then(|| format!("{} does not offer it", name(&key, cx))))
        }
        "new_shell" | "new_agent" | "new_shell_picker" | "new_agent_picker" | "new_tab_picker" => {
            closed(&owner(&actions::current_target(view, cx))?, cx)
        }
        "new_tab_without_project" => closed(&owner(std::path::Path::new(""))?, cx),
        "new_terminal" => closed(&owner(&crate::panel::panel_target(view, cx))?, cx),
        "split_right" | "split_down" if view.file_shown(cx) => None,
        "clear" | "paste" if view.file_shown(cx) => None,
        "split_right" | "split_down" | "rename_tab" | "move_out_of_project" | "clear" | "paste" => closed(&tab()?, cx),
        "rename_workspace"
        | "ask_nucleus"
        | "restart_nucleus"
        | "new_nucleus_conversation"
        | "choose_nucleus_agent"
        | "new_nucleus_note"
        | "nucleus_item_actions" => closed(&host()?, cx),
        _ => None,
    }
}

fn name(key: &Key, cx: &App) -> String {
    super::uplink(cx).map(|uplink| uplink.read(cx).device_name(key)).unwrap_or_default()
}

fn only(key: &Key, cx: &App) -> String {
    format!("only in Nucli on {}", name(key, cx))
}

fn closed(key: &Key, cx: &App) -> Option<String> {
    match remote_actions::catalog(key, cx) {
        None => Some(format!("{} is offline", name(key, cx))),
        Some(catalog) => (!catalog.control).then(|| format!("this computer only watches {}", name(key, cx))),
    }
}

pub fn guard(root: Stateful<gpui::Div>, cx: &mut Context<WorkspaceView>) -> Stateful<gpui::Div> {
    KEYS.iter().filter_map(|name| commands::find(name)).fold(root, |root, command| {
        let listener = cx.listener(move |view, _: &dyn gpui::Action, _, cx| match reason(view, command.name, cx) {
            Some(reason) => {
                let title = format!("{} is not possible here", command.title.trim_end_matches('…'));
                actions::alert(&view.workspace, &title, format!("{}.", crate::ui::title(&reason)), cx);
            }
            None => cx.propagate(),
        });
        root.on_boxed_action(&*(command.action)(), listener)
    })
}
