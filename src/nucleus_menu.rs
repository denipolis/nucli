use std::path::{Path, PathBuf};

use gpui::{App, Context, Div, Entity, InteractiveElement, MouseButton, Stateful, StatefulInteractiveElement, Window};

use crate::chat_text::Spot;
use crate::menu::{self, Item};
use crate::nucleus_tabs::Tab;
use crate::session::Session;
use crate::window::WorkspaceView;
use crate::{actions, file_view, nucleus, nucleus_view, review};

pub trait NucleusMenu: InteractiveElement {
    fn nucleus_menu(self, build: impl Fn(&WorkspaceView, &App) -> Vec<Item> + 'static) -> Self {
        self.on_mouse_down(MouseButton::Right, move |event, window, cx| {
            let Some(root) = window.root::<WorkspaceView>().flatten() else { return };
            root.update(cx, |view, cx| {
                if !nucleus::shown(view, cx) {
                    return;
                }
                let items = build(view, cx);
                if !items.is_empty() {
                    cx.stop_propagation();
                    view.open_menu(event.position, items, cx);
                }
            });
        })
    }
}

impl<T: InteractiveElement> NucleusMenu for T {}

pub fn sections(groups: impl IntoIterator<Item = Vec<Item>>) -> Vec<Item> {
    let mut items = Vec::new();
    for group in groups.into_iter().filter(|group| !group.is_empty()) {
        if !items.is_empty() {
            items.push(Item::Separator);
        }
        items.extend(group);
    }
    items
}

#[cfg(test)]
pub fn labels(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .map(|item| match item {
            Item::Action { label, .. } => label.to_string(),
            Item::Separator => "-".into(),
            _ => String::new(),
        })
        .collect()
}

fn reveal(path: &Path, folder: &Path) -> Item {
    if cfg!(target_os = "macos") {
        let path = path.to_path_buf();
        menu::action(actions::reveal_label(), move |_, _, cx| cx.reveal_path(&path))
    } else {
        let folder = folder.to_path_buf();
        menu::action("Open Folder", move |_, _, cx| cx.open_with_system(&folder))
    }
}

pub fn project(view: &WorkspaceView, path: &Path, cx: &App) -> Vec<Item> {
    let Some(state) = view.state(cx) else { return Vec::new() };
    if path.as_os_str().is_empty() {
        return Vec::new();
    }
    let mut items = Vec::new();
    if state.project(path).is_some() {
        let open = path.to_path_buf();
        items
            .push(menu::action("Open Project", move |view, window, cx| actions::show_project(view, &open, window, cx)));
        if !nucleus::watch_only(view, cx) {
            let terminal = path.to_path_buf();
            items.push(menu::action("Open in Terminal", move |view, window, cx| {
                actions::new_terminal_in(view, &terminal, window, cx)
            }));
        }
    }
    if state.host.is_none() {
        items.push(reveal(path, path));
    }
    items.push(menu::copy("Copy Path", path.to_string_lossy()));
    items
}

pub fn file(view: &WorkspaceView, project: &Path, path: &str, deleted: bool, cx: &App) -> Vec<Item> {
    let local = view.state(cx).is_some_and(|state| state.host.is_none());
    file_items(project, path, deleted, local, |full| file_view::open_with_menu(view, full, cx))
}

fn file_items(
    project: &Path,
    path: &str,
    deleted: bool,
    local: bool,
    open_with: impl FnOnce(PathBuf) -> Vec<Item>,
) -> Vec<Item> {
    let full = project.join(path);
    let mut items = Vec::new();
    if !deleted {
        let (root, path) = (project.to_path_buf(), path.to_string());
        items.push(menu::action("Open in Editor", move |view, window, cx| {
            file_view::open_file(view, &root, &path, None, window, cx)
        }));
    }
    if local {
        if !deleted {
            items.extend(open_with(full.clone()));
        }
        let folder = full.parent().unwrap_or(project);
        items.push(reveal(if deleted { folder } else { &full }, folder));
    }
    if !items.is_empty() {
        items.push(Item::Separator);
    }
    items.extend(file_view::copy_paths(&full, path));
    items
}

pub fn changed_file(
    row: Stateful<Div>,
    project: PathBuf,
    path: String,
    review: Option<(u64, char)>,
    cx: &Context<WorkspaceView>,
) -> Stateful<Div> {
    let (root, file_path) = (project.clone(), path.clone());
    let show = move |view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>| {
        if let Some((id, status)) = review {
            if review::current_id(view, &root, cx) == Some(id) {
                nucleus_view::open_review_diff(view, root.clone(), file_path.clone(), id, status == 'U', window, cx);
            }
        } else {
            nucleus_view::open_diff(view, root.clone(), file_path.clone(), None, window, cx);
        }
    };
    let click = show.clone();
    row.on_click(cx.listener(move |view, _, window, cx| click(view, window, cx))).nucleus_menu(move |view, cx| {
        let mut items = vec![menu::action("Show Diff", show.clone())];
        items.extend(file(view, &project, &path, matches!(review, Some((_, 'D'))), cx));
        items
    })
}

fn whole(index: usize) -> (Spot, Spot) {
    let from = Spot { message: index, line: 0, cell: 0, offset: 0 };
    (from, Spot { message: index, line: usize::MAX, cell: usize::MAX, offset: usize::MAX })
}

pub fn message(view: &WorkspaceView, session: &Entity<Session>, index: usize, cx: &App) -> Vec<Item> {
    let data = session.read(cx);
    let Some(message) = data.chat.messages.get(index) else { return Vec::new() };
    let (from, to) = whole(index);
    let text = crate::chat_text::copied(&data.chat.messages, &data.chat.links, from, to);
    let mut items = vec![
        menu::copy("Copy Text", text.clone()),
        menu::copy("Copy as Markdown", crate::chat::message_markdown(message)),
    ];
    if nucleus::watch_only(view, cx) {
        return items;
    }
    items.push(Item::Separator);
    let reply = session.clone();
    items.push(menu::action("Reply", move |_, window, cx| {
        reply.update(cx, |session, cx| session.reply_to(index, window, cx))
    }));
    if !data.nucleus && nucleus::session(view, cx).is_some() {
        let quote = format!("tab {} ({})\n{text}", crate::uplink::plain_id(&data.id), data.display_title());
        items.push(menu::action("Mention in Nucleus", move |view, window, cx| {
            nucleus::select_tab(view, Tab::Chat, window, cx);
            if let Some(chat) = nucleus::session(view, cx) {
                chat.update(cx, |chat, cx| chat.quote(quote.clone(), window, cx));
            }
        }));
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_actions_respect_host_and_deletion() {
        let project = Path::new("project");
        let labels = |deleted, local| {
            file_items(project, "src/a b.rs", deleted, local, |full| {
                assert!(local && !deleted);
                assert_eq!(full, project.join("src/a b.rs"));
                vec![menu::action("Open in Default App", |_, _, _| {})]
            })
            .into_iter()
            .filter_map(|item| match item {
                Item::Action { label, .. } => Some(label.to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
        };
        let reveal = if cfg!(target_os = "macos") { "Reveal in Finder" } else { "Open Folder" };
        assert_eq!(
            labels(false, true),
            ["Open in Editor", "Open in Default App", reveal, "Copy Path", "Copy Relative Path"]
        );
        assert_eq!(labels(true, true), [reveal, "Copy Path", "Copy Relative Path"]);
        assert_eq!(labels(false, false), ["Open in Editor", "Copy Path", "Copy Relative Path"]);
        assert_eq!(labels(true, false), ["Copy Path", "Copy Relative Path"]);
    }

    #[test]
    fn message_copies_cover_the_whole_message() {
        use crate::messages::{Message, Role};
        let messages = [
            Message::new(Role::User, "before"),
            Message::new(Role::Assistant, "**Done** with `x`\n\n- first\n- second"),
            Message::new(Role::User, "after"),
        ];
        let (from, to) = whole(1);
        let text = crate::chat_text::copied(&messages, &Default::default(), from, to);
        assert_eq!(text, "Done with x\nfirst\nsecond");
        let mut command = Message::new(Role::User, "! ls");
        command.output = "a\nb".into();
        assert_eq!(crate::chat::message_markdown(&command), "! ls\n\n```\na\nb\n```");
        command.text = "/cost".into();
        assert_eq!(crate::chat::message_markdown(&command), "/cost\n\na\nb");
        assert_eq!(crate::chat::message_markdown(&messages[1]), messages[1].text);
    }
}
