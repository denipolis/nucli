use std::path::Path;

use gpui::{
    AnyElement, Context, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};

use crate::commands;
use crate::history::relative_age;
use crate::icons;
use crate::nucleus_menu::NucleusMenu;
use crate::palette::Run;
use crate::paths;
use crate::settings;
use crate::store::Launcher;
use crate::ui;
use crate::window::WorkspaceView;

fn section(title: &str, cx: &Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    div()
        .mt(px(18.0))
        .mb(px(4.0))
        .flex()
        .gap(px(8.0))
        .items_center()
        .text_color(theme.faint)
        .child(ui::title(title))
        .child(div().flex_1().h(px(1.0)).bg(theme.border))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn row(
    id: SharedString,
    glyph: &'static str,
    color: Hsla,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    run: Run,
    cx: &mut Context<WorkspaceView>,
) -> gpui::Stateful<gpui::Div> {
    let theme = ui::theme(cx);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(8.0))
        .py(px(3.0))
        .hover(|style| style.bg(theme.hover))
        .child(div().w(px(16.0)).text_color(color).child(glyph))
        .child(div().min_w_0().truncate().child(title.into()))
        .child(div().flex_1().min_w_0().truncate().text_color(theme.faint).child(subtitle.into()))
        .child(div().text_color(theme.faint).child(crate::spinner::text(detail)))
        .on_click(cx.listener(move |view, _, window, cx| run(view, window, cx)))
}

pub fn project(view: &mut WorkspaceView, path: &Path, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let Some(project) =
        view.state(cx).and_then(|state| state.project(path)).filter(|project| !project.is_scratch()).cloned()
    else {
        return empty(view, cx);
    };
    let remote = crate::actions::away(view, path, cx);
    let store = view.store(cx);
    let last_launcher = store.last_launcher.clone();
    let shell = if remote { String::new() } else { store.terminal_shell(&view.workspace, cx) };
    let conversations = store.conversations_for(&project.path).cloned();
    let tab_infos: Vec<crate::sidebar::TabInfo> = project
        .tabs
        .iter()
        .filter_map(|id| store.session(id))
        .map(|session| crate::sidebar::TabInfo::new(session.read(cx), &theme))
        .collect();
    let place = |path: &Path| if remote { crate::uplink::place::short(path) } else { paths::display(path) };
    let folders: Vec<String> = project
        .tabs
        .iter()
        .filter_map(|id| store.session(id))
        .map(|session| {
            let session = session.read(cx);
            match &session.remote {
                _ if !session.is_running() => "exited".into(),
                Some(there) => there.cwd.clone().unwrap_or_else(|| place(session.working_dir())),
                None => paths::display(session.working_dir()),
            }
        })
        .collect();
    let open: Vec<String> = project
        .tabs
        .iter()
        .filter_map(|id| store.session(id))
        .filter_map(|session| {
            let session = session.read(cx);
            let there = || session.agent_info.as_ref().filter(|_| session.is_running())?.conversation.clone();
            session.conversation.clone().or_else(there)
        })
        .collect();
    let settings = settings::of_project(cx, &view.workspace, &project.path).into_owned();
    let tint = project.color.map(|color| color.color(theme.dark)).unwrap_or(theme.accent);
    let branch = match remote {
        true => store.branches.get(&project.path).cloned(),
        false => crate::git::current_branch(&project.path),
    };
    let branch = branch.map(|branch| format!("  {} {branch}", icons::BRANCH)).unwrap_or_default();
    let last = settings.tabs.default_agent.clone().or(project.last_launcher.clone()).or(last_launcher);
    let menu_path = path.to_path_buf();
    let mut content = div().w(px(720.0)).max_w_full().flex().flex_col().pt(px(40.0)).pb(px(40.0)).child(
        div()
            .flex()
            .nucleus_menu(move |view, cx| crate::nucleus_menu::project(view, &menu_path, cx))
            .gap(px(12.0))
            .items_center()
            .child(div().flex_none().w(px(34.0)).text_size(px(26.0)).text_color(tint).child(icons::FOLDER))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(div().text_size(px(20.0)).child(project.display_name()))
                    .children(
                        view.state(cx)
                            .and_then(|state| crate::uplink::mark::of_project(state, &project, cx))
                            .map(|place| place.label(None, &theme)),
                    )
                    .child(
                        div()
                            .flex()
                            .text_color(theme.muted)
                            .child(div().min_w_0().truncate().child(place(&project.path)))
                            .child(div().flex_none().child(branch)),
                    ),
            ),
    );
    let control = crate::backend::Backend::of(&view.workspace, &project.path, cx).controls(cx);
    if control {
        content = content.child(section("new", cx));
    }
    if remote {
        for (index, launcher) in
            crate::uplink::remote_actions::launchers(&view.workspace, &project.path, cx).into_iter().enumerate()
        {
            let (glyph, color) = if launcher.agent {
                let (glyph, color) = icons::agent(&launcher.command);
                (glyph, color.color(theme.dark))
            } else {
                (icons::TERMINAL, theme.muted)
            };
            let title = format!("new {} {}", launcher.name, if launcher.agent { "session" } else { "tab" });
            let (target, name) = (project.path.clone(), launcher.name.clone());
            let run: Run = std::rc::Rc::new(move |view, _, cx| {
                crate::uplink::remote_actions::open_launcher(view, &target, &name, cx)
            });
            content = content.child(row(
                format!("new-remote-{index}").into(),
                glyph,
                color,
                title,
                launcher.command,
                "",
                run,
                cx,
            ));
        }
    }
    let mut agents: Vec<_> = settings.offered().cloned().collect();
    if remote {
        agents.clear();
    }
    agents.sort_by_key(|profile| Some(&profile.id) != last.as_ref());
    let new_agent = commands::key_for("new_agent", cx);
    for (index, profile) in agents.into_iter().enumerate() {
        let detail = if index == 0 && !new_agent.is_empty() { new_agent.clone() } else { String::new() };
        let target = project.path.clone();
        let summary = profile.summary();
        let title = format!("new {} session", profile.name);
        let (glyph, color) = profile.icon();
        let run: Run = std::rc::Rc::new(move |view, window, cx| {
            crate::actions::launch(view, &target, Launcher::Agent(profile.clone()), window, cx);
        });
        content = content.child(row(
            format!("new-agent-{index}").into(),
            glyph,
            color.color(theme.dark),
            title,
            summary,
            detail,
            run,
            cx,
        ));
    }
    for (index, shell) in settings.shells.iter().filter(|shell| shell.is_launchable() && !remote).cloned().enumerate() {
        let target = project.path.clone();
        let title = format!("new {} tab", shell.name);
        let path = shell.path.clone();
        let run: Run = std::rc::Rc::new(move |view, window, cx| {
            crate::actions::launch(view, &target, Launcher::Shell(shell.clone()), window, cx);
        });
        content = content.child(row(
            format!("new-shell-{index}").into(),
            icons::TERMINAL,
            theme.muted,
            title,
            path,
            "",
            run,
            cx,
        ));
    }
    let terminal_target = project.path.clone();
    if control {
        content = content.child(row(
            "new-terminal".into(),
            icons::PANEL,
            theme.muted,
            "new terminal in the panel",
            shell,
            commands::key_for("new_terminal", cx),
            std::rc::Rc::new(move |view, window, cx| {
                crate::actions::new_terminal_in(view, &terminal_target, window, cx)
            }),
            cx,
        ));
    }
    if !tab_infos.is_empty() {
        content = content.child(section("tabs", cx));
        for (info, folder) in tab_infos.into_iter().zip(folders) {
            let target = info.id.clone();
            let status = info.status.clone().map(|(glyph, _)| glyph).unwrap_or_default();
            content = content.child(
                row(
                    SharedString::from(format!("open-{}", info.id)),
                    info.glyph.0,
                    info.glyph.1.map(|color| color.color(theme.dark)).unwrap_or(theme.muted),
                    info.title.clone(),
                    folder,
                    status,
                    std::rc::Rc::new(move |view, window, cx| view.select_tab(&target, window, cx)),
                    cx,
                )
                .nucleus_menu(move |view, cx| crate::nucleus_actions::session_menu(view, &info.id, true, cx)),
            );
        }
    }
    content = content.child(section("conversations", cx));
    if remote {
        content = remote_conversations(view, content, &project.path, &open, cx);
        return frame(content);
    }
    let loaded = conversations.is_some();
    match conversations {
        None => {
            content = content.child(div().px(px(8.0)).child(ui::loading("conversations-loading", "Loading", &theme)))
        }
        Some(list) if list.is_empty() => {
            content =
                content.child(div().px(px(8.0)).text_color(theme.faint).child("no conversations in this folder yet"))
        }
        Some(list) => {
            for (index, conversation) in list.into_iter().take(12).enumerate() {
                let detail = if open.contains(&conversation.id) { "open" } else { "" };
                let subtitle =
                    format!("{} · {}", settings.agent_name(&conversation.profile), relative_age(conversation.modified));
                let target = project.path.clone();
                let title = conversation.title.clone();
                let (glyph, color) = icons::agent(conversation.kind.command());
                content = content.child(row(
                    format!("conversation-{index}").into(),
                    glyph,
                    color.color(theme.dark),
                    title,
                    subtitle,
                    detail,
                    std::rc::Rc::new(move |view, window, cx| {
                        crate::actions::launch(view, &target, Launcher::Resume(conversation.clone()), window, cx)
                    }),
                    cx,
                ));
            }
        }
    }
    content = content.child(section("folder", cx));
    let target = project.path.clone();
    content = content.child(row(
        "reveal".into(),
        icons::REVEAL,
        theme.muted,
        crate::actions::reveal_label(),
        "",
        "",
        std::rc::Rc::new(move |_, _, cx| cx.reveal_path(&target)),
        cx,
    ));
    if !loaded {
        let path = project.path.clone();
        cx.defer(move |cx| crate::store::store(cx).update(cx, |store, cx| store.refresh_conversations(path, cx)));
    }
    frame(content)
}

fn frame(content: gpui::Div) -> AnyElement {
    div()
        .id("overview")
        .size_full()
        .overflow_y_scroll()
        .flex()
        .justify_center()
        .px(px(24.0))
        .child(content)
        .into_any_element()
}

fn remote_conversations(
    view: &WorkspaceView,
    mut content: gpui::Div,
    path: &Path,
    open: &[String],
    cx: &mut Context<WorkspaceView>,
) -> gpui::Div {
    let theme = ui::theme(cx);
    let Some((key, project)) = crate::uplink::remote_actions::owner(&view.workspace, path, cx) else { return content };
    let list = crate::uplink::remote_actions::conversations(view, key, cx);
    if let Some(reason) = crate::uplink::computers::absent(&view.workspace, path, cx) {
        content = content.child(div().px(px(8.0)).text_color(theme.muted).child(reason));
        if list.is_none() {
            return content;
        }
    }
    let Some(list) = list else {
        return content.child(div().px(px(8.0)).child(ui::loading("conversations-loading", "Loading", &theme)));
    };
    let list: Vec<_> = list.into_iter().filter(|item| item.project == project).take(12).collect();
    if list.is_empty() {
        return content.child(div().px(px(8.0)).text_color(theme.faint).child("no conversations in this folder yet"));
    }
    for (index, item) in list.into_iter().enumerate() {
        let modified = std::time::UNIX_EPOCH + std::time::Duration::from_secs(item.modified);
        let subtitle = format!("{} · {}", item.profile, relative_age(modified));
        let (glyph, color) = icons::agent(&item.agent);
        let (path, id) = (path.to_path_buf(), item.id.clone());
        let detail = if open.contains(&item.id) { "open" } else { "" };
        content = content.child(row(
            format!("conversation-{index}").into(),
            glyph,
            color.color(theme.dark),
            item.title,
            subtitle,
            detail,
            std::rc::Rc::new(move |view, _, cx| crate::uplink::remote_actions::resume(view, &path, &id, cx)),
            cx,
        ));
    }
    content
}

fn missing(
    reason: String,
    closed: Option<(crate::uplink::wire::Key, String)>,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let theme = ui::theme(cx);
    let open = closed.map(|(key, name)| {
        let run: Run = std::rc::Rc::new(move |_, _, cx| crate::uplink::sidebar::open_workspace(key, name.clone(), cx));
        row("open-there".into(), icons::WINDOW, theme.accent, "Open Workspace", "", "", run, cx).flex_none()
    });
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(20.0))
        .child(div().text_color(theme.faint).child(nucli_core::logo::TEXT))
        .child(div().px(px(24.0)).text_color(theme.muted).child(reason))
        .children(open)
        .into_any_element()
}

pub fn empty(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) -> AnyElement {
    if let Some((reason, closed)) = crate::uplink::computers::missing(&view.workspace, cx) {
        return missing(reason, closed, cx);
    }
    let theme = ui::theme(cx);
    let lines = [
        ("new_shell", "new shell, hold to choose"),
        ("new_agent", "new agent, hold to choose"),
        ("toggle_terminal", "terminal"),
        ("open_project", "open project"),
        ("command_palette", "command palette"),
    ];
    let mut keys = div().flex().flex_col().items_end().gap(px(4.0)).text_color(theme.accent);
    let mut labels = div().flex().flex_col().gap(px(4.0)).text_color(theme.muted);
    for (name, label) in lines {
        keys = keys.child(div().child(commands::key_for(name, cx)));
        labels = labels.child(div().child(label));
    }
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(20.0))
        .child(div().text_color(theme.faint).child(nucli_core::logo::TEXT))
        .child(div().flex().gap(px(16.0)).child(keys).child(labels))
        .child(div().text_color(theme.faint).child("or drop a folder here"))
        .into_any_element()
}
