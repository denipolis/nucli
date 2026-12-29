use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    App, AppContext, Context, ExternalPaths, Focusable, InteractiveElement, PathPromptOptions, PromptLevel, Stateful,
    Window,
};

use crate::agents;
use crate::commands::*;
use crate::docks_view;
use crate::history::Conversation;
use crate::hold::{self, Launch};
use crate::icons;
use crate::menu::{self, Item};
use crate::palette::{self, Palette};
use crate::persist::{Dock, Selected, View};
use crate::session::Kind;
use crate::settings::{self, ConfirmClose, ProjectClick, TabPosition};
use crate::store::{self, Launcher, Workspace};
use crate::terminal::links::Target;
use crate::text_input::{InputEvent, TextInput};
use crate::window::{Rename, WorkspaceView};

pub fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Reveal in Finder"
    } else if cfg!(windows) {
        "Reveal in Explorer"
    } else {
        "Reveal in File Manager"
    }
}

pub fn current_target(view: &WorkspaceView, cx: &App) -> PathBuf {
    view.current_project_path(cx).unwrap_or_default()
}

pub fn launch(
    view: &mut WorkspaceView,
    project: &Path,
    launcher: Launcher,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    if away(view, project, cx) {
        let agent = match &launcher {
            Launcher::Agent(_) | Launcher::Task { .. } | Launcher::Resume(_) => Some(true),
            Launcher::Shell(_) | Launcher::Terminal => Some(false),
        };
        crate::uplink::remote_actions::launch(view, project, agent, window, cx);
        return;
    }
    if let Launcher::Resume(conversation) = &launcher
        && let Some(id) = view.state(cx).and_then(|state| {
            state.ordered_tabs().into_iter().find(|id| {
                view.store(cx).session(id).is_some_and(|session| {
                    let session = session.read(cx);
                    session.is_running() && session.conversation.as_deref() == Some(conversation.id.as_str())
                })
            })
        })
    {
        view.select_tab(&id, window, cx);
        return;
    }
    let workspace = view.workspace.clone();
    let project = project.to_path_buf();
    let after = (settings::get(cx).tabs.position == TabPosition::Next)
        .then(|| view.state(cx).and_then(|state| state.selected_tab()).map(String::from))
        .flatten();
    let id = store::store(cx).update(cx, |store, cx| store.open_tab(&workspace, &project, launcher, after, cx));
    if let Some(id) = id {
        view.select_tab(&id, window, cx);
    }
}

pub fn last_launcher(view: &WorkspaceView, project: &Path, cx: &App) -> Option<Launcher> {
    let settings = settings::of(cx, &view.workspace);
    let store = view.store(cx);
    let names = [
        view.state(cx).and_then(|state| state.project(project)).and_then(|project| project.last_launcher.clone()),
        store.last_launcher.clone(),
    ];
    for name in names.into_iter().flatten() {
        if let Some(profile) = settings.offered().find(|profile| profile.id == name) {
            return Some(Launcher::Agent(profile.clone()));
        }
        if let Some(shell) = settings.shells.iter().find(|shell| shell.name == name && shell.is_launchable()) {
            return Some(Launcher::Shell(shell.clone()));
        }
    }
    settings.offered().next().map(|profile| Launcher::Agent(profile.clone())).or_else(|| {
        settings.shells.iter().find(|shell| shell.is_launchable()).map(|shell| Launcher::Shell(shell.clone()))
    })
}

fn last_agent(view: &WorkspaceView, project: &Path, cx: &App) -> Option<agents::AgentProfile> {
    let settings = settings::of_project(cx, &view.workspace, project);
    let store = view.store(cx);
    let own = view.state(cx).and_then(|state| state.project(project));
    [
        settings.tabs.default_agent.clone(),
        own.and_then(|project| project.last_agent.clone()),
        own.and_then(|project| project.last_launcher.clone()),
        store.last_agent.clone(),
        store.last_launcher.clone(),
    ]
    .into_iter()
    .flatten()
    .find_map(|name| settings.offered().find(|profile| profile.id == name))
    .or_else(|| settings.offered().next())
    .cloned()
}

fn last_shell(view: &WorkspaceView, cx: &App) -> Option<agents::ShellProfile> {
    if let Some(shell) = settings::of(cx, &view.workspace).default_shell() {
        return Some(shell.clone());
    }
    let shells = settings::get(cx).shells.iter().filter(|shell| shell.is_launchable());
    let last = view.store(cx).last_shell.as_ref();
    let name = view.store(cx).last_launcher.as_ref();
    shells
        .clone()
        .find(|shell| Some(&shell.path) == last && Some(&shell.name) == name)
        .or_else(|| shells.clone().find(|shell| Some(&shell.path) == last))
        .or_else(|| shells.clone().next())
        .cloned()
}

fn remote(view: &WorkspaceView, cx: &App) -> bool {
    view.state(cx).is_some_and(|state| state.host.is_some())
}

pub fn away(view: &WorkspaceView, project: &Path, cx: &App) -> bool {
    crate::uplink::remote_actions::is_away(view, project, cx)
}

pub fn toggle_keep_awake(view: &WorkspaceView, cx: &mut App) {
    if remote(view, cx) {
        crate::uplink::remote_actions::toggle_keep_awake(&view.workspace, cx);
    } else {
        crate::awake::toggle(cx);
    }
}

pub fn open_launch(view: &mut WorkspaceView, kind: Launch, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let target = current_target(view, cx);
    if away(view, &target, cx) {
        crate::uplink::remote_actions::launch_first(view, &target, kind == Launch::Agent, window, cx);
        return;
    }
    let launcher = match kind {
        Launch::Shell => last_shell(view, cx).map(Launcher::Shell),
        Launch::Agent => last_agent(view, &target, cx).map(Launcher::Agent),
    };
    match launcher {
        Some(launcher) => launch(view, &target, launcher, window, cx),
        None => picker(view, &target, window, cx),
    }
}

pub fn choose_launch(view: &mut WorkspaceView, kind: Launch, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let target = current_target(view, cx);
    if away(view, &target, cx) {
        crate::uplink::remote_actions::launch(view, &target, Some(kind == Launch::Agent), window, cx);
        return;
    }
    pick(view, &target, Some(kind), window, cx);
}

pub fn picker(view: &mut WorkspaceView, project: &Path, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if away(view, project, cx) {
        crate::uplink::remote_actions::launch(view, project, None, window, cx);
        return;
    }
    pick(view, project, None, window, cx);
}

fn pick(
    view: &mut WorkspaceView,
    project: &Path,
    only: Option<Launch>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let settings = settings::of(cx, &view.workspace).clone();
    let theme = view.theme(cx);
    let last = match only {
        Some(Launch::Agent) => last_agent(view, project, cx).map(|profile| profile.id),
        Some(Launch::Shell) => last_shell(view, cx).map(|shell| shell.name),
        None => view
            .state(cx)
            .and_then(|state| state.project(project))
            .and_then(|project| project.last_launcher.clone())
            .or(view.store(cx).last_launcher.clone()),
    };
    let (with_agents, with_shells) = (only != Some(Launch::Shell), only != Some(Launch::Agent));
    let mut items = Vec::new();
    let mut digit = 0;
    let mut initial = 0;
    for profile in settings.offered().filter(|_| with_agents) {
        digit += 1;
        if Some(&profile.id) == last.as_ref() {
            initial = items.len();
        }
        let target = project.to_path_buf();
        let launcher = Launcher::Agent(profile.clone());
        let (glyph, color) = profile.icon();
        let mut item = palette::Item::new(profile.name.clone(), move |view, window, cx| {
            launch(view, &target, launcher.clone(), window, cx)
        })
        .subtitle(profile.summary())
        .glyph(glyph, Some(color.color(theme.dark)))
        .detail(if digit <= 9 { digit.to_string() } else { String::new() })
        .section("agents");
        item.digit = Some(digit);
        items.push(item);
    }
    for shell in settings.shells.iter().filter(|shell| with_shells && shell.is_launchable()) {
        digit += 1;
        if Some(&shell.name) == last.as_ref() && !settings.offered().any(|profile| Some(&profile.id) == last.as_ref()) {
            initial = items.len();
        }
        let target = project.to_path_buf();
        let launcher = Launcher::Shell(shell.clone());
        let mut item = palette::Item::new(shell.name.clone(), move |view, window, cx| {
            launch(view, &target, launcher.clone(), window, cx)
        })
        .subtitle(shell.path.clone())
        .glyph(icons::TERMINAL, None)
        .detail(if digit <= 9 { digit.to_string() } else { String::new() })
        .section("shells");
        item.digit = Some(digit);
        items.push(item);
    }
    let open: Vec<String> = view
        .state(cx)
        .and_then(|state| state.project(project))
        .map(|project| {
            project
                .tabs
                .iter()
                .filter_map(|id| view.store(cx).session(id))
                .filter_map(|session| session.read(cx).conversation.clone())
                .collect()
        })
        .unwrap_or_default();
    if let Some(list) = view.store(cx).conversations_for(project).filter(|_| with_agents).cloned() {
        for conversation in list.into_iter().take(15) {
            let target = project.to_path_buf();
            let detail = format!(
                "{} · {}{}",
                settings.agent_name(&conversation.profile),
                crate::history::relative_age(conversation.modified),
                if open.contains(&conversation.id) { " · open" } else { "" }
            );
            let launcher = Launcher::Resume(conversation.clone());
            let (glyph, color) = icons::agent(conversation.kind.command());
            items.push(
                palette::Item::new(conversation.title.clone(), move |view, window, cx| {
                    launch(view, &target, launcher.clone(), window, cx)
                })
                .glyph(glyph, Some(color.color(theme.dark)))
                .detail(detail)
                .section("conversations"),
            );
        }
    }
    let name = view
        .state(cx)
        .and_then(|state| state.project(project))
        .map(|project| project.display_name())
        .unwrap_or_default();
    let palette = cx.new(|cx| {
        let title = match only {
            Some(Launch::Shell) => "new shell",
            Some(Launch::Agent) => "new agent",
            None => "new tab",
        };
        let mut palette = Palette::new(title, &format!("in {name}"), items, initial, cx);
        palette.digits = true;
        palette
    });
    view.show_palette(palette, window, cx);
    let path = project.to_path_buf();
    store::store(cx).update(cx, |store, cx| store.refresh_conversations(path, cx));
}

pub fn prompt(
    view: &mut WorkspaceView,
    title: &str,
    value: &str,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    done: impl Fn(String, &mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>) + 'static,
) {
    let done = Rc::new(done);
    let item = palette::Item::new(title.to_string(), move |view, window, cx| {
        let text = view.prompt_text.trim().to_string();
        done(text, view, window, cx)
    });
    view.prompt_text = value.to_string();
    let value = value.to_string();
    let palette = cx.new(|cx| {
        let mut palette = Palette::new(title, "", vec![item], 0, cx);
        palette.set_prompt(cx);
        palette.input.update(cx, |input, cx| input.set_text(&value, cx));
        palette
    });
    view.show_palette(palette, window, cx);
}

pub fn choose_folder(
    view: &mut WorkspaceView,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    done: impl FnOnce(PathBuf, &mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>) + 'static,
) {
    if remote(view, cx) {
        crate::uplink::computers::open_project(view, window, cx);
        return;
    }
    pick_folder(window, cx, done);
}

pub fn pick_folder(
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    done: impl FnOnce(PathBuf, &mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>) + 'static,
) {
    let receiver = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Open".into()),
    });
    cx.spawn_in(window, async move |this, cx| {
        if let Ok(Ok(Some(paths))) = receiver.await
            && let Some(path) = paths.into_iter().next()
        {
            let _ = this.update_in(cx, |view, window, cx| done(path, view, window, cx));
        }
    })
    .detach();
}

pub fn open_folder(
    view: &mut WorkspaceView,
    path: PathBuf,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> PathBuf {
    if crate::uplink::place::is_away(&path) {
        let reason =
            "Open it as a project on its computer first. Projects that are open there open here with Open Project….";
        alert(&view.workspace.clone(), "A folder of another computer does not open here", reason.into(), cx);
        return PathBuf::new();
    }
    if remote(view, cx) {
        let reason = "This window shows a workspace of another computer. Open the folder in a workspace of this computer, or a project of that computer with Open Project….";
        alert(&view.workspace.clone(), "A folder of this computer does not open here", reason.into(), cx);
        return PathBuf::new();
    }
    let workspace = view.workspace.clone();
    let (owner, path) = store::store(cx).update(cx, |store, cx| store.add_project(&workspace, path, cx));
    if owner == view.workspace {
        view.select(Some(Selected::Project(path.clone())), window, cx);
    } else {
        cx.defer(move |cx| {
            if let Some(handle) = crate::window::open(&owner, cx) {
                let _ = handle.update(cx, |view, window, cx| view.select(Some(Selected::Project(path)), window, cx));
            }
        });
    }
    PathBuf::new()
}

pub fn click_project(view: &mut WorkspaceView, path: &Path, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let last = (settings::get(cx).tabs.project_click == ProjectClick::LastTab
        && !crate::nucleus::shown(view, cx)
        && view.current_project_path(cx).as_deref() != Some(path))
    .then(|| view.state(cx).and_then(|state| state.project(path)))
    .flatten()
    .and_then(|project| project.active_tab.clone().filter(|tab| project.tabs.contains(tab)))
    .filter(|tab| view.store(cx).session(tab).is_some());
    match last {
        Some(tab) => view.select_tab(&tab, window, cx),
        None => show_project(view, path, window, cx),
    }
}

pub fn show_project(view: &mut WorkspaceView, path: &Path, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    view.select(Some(Selected::Project(path.to_path_buf())), window, cx);
    if crate::nucleus::shown(view, cx) {
        return;
    }
    let workspace = view.workspace.clone();
    store::store(cx).update(cx, |store, cx| {
        if let Some(project) = store.workspace_mut(&workspace).and_then(|state| state.project_mut(path)) {
            project.file_shown = project.active_file().is_some();
        }
        store.changed(cx);
    });
    view.focus_current(window, cx);
}

pub fn new_terminal_in(view: &mut WorkspaceView, path: &Path, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if away(view, path, cx) {
        crate::uplink::remote_actions::new_terminal(view, path, cx);
        return;
    }
    let workspace = view.workspace.clone();
    let path = path.to_path_buf();
    let nucleus = crate::nucleus::shown(view, cx);
    let id = store::store(cx).update(cx, |store, cx| {
        let shown = store
            .workspace(&workspace)
            .and_then(|state| state.project(&path))
            .is_some_and(|project| project.terminal_shown);
        let id = store.open_tab(&workspace, &path, Launcher::Terminal, None, cx)?;
        if nucleus && let Some(project) = store.workspace_mut(&workspace).and_then(|state| state.project_mut(&path)) {
            project.terminal_shown = shown;
        }
        Some(id)
    });
    if nucleus {
        if let Some(id) = id {
            crate::panel::select_terminal(view, &path, &id, window, cx);
        }
        return;
    }
    if view.current_project_path(cx).as_deref() != Some(path.as_path()) {
        view.select(Some(Selected::Project(path.clone())), window, cx);
    }
    if let Some(id) = id
        && let Some(session) = view.store(cx).session(&id)
    {
        let focus = session.read(cx).focus.clone();
        window.focus(&focus, cx);
    }
    cx.notify();
}

pub fn resume_anywhere(
    view: &mut WorkspaceView,
    conversation: Conversation,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let path = crate::worktree::project_of(&conversation.cwd).unwrap_or(&conversation.cwd).to_path_buf();
    let workspace = view.workspace.clone();
    let (owner, path) = store::store(cx).update(cx, |store, cx| store.add_project(&workspace, path, cx));
    if owner == view.workspace {
        launch(view, &path, Launcher::Resume(conversation), window, cx);
    } else {
        cx.defer(move |cx| {
            if let Some(handle) = crate::window::open(&owner, cx) {
                let _ = handle
                    .update(cx, |view, window, cx| launch(view, &path, Launcher::Resume(conversation), window, cx));
            }
        });
    }
}

fn running_agent(view: &WorkspaceView, id: &str, cx: &App) -> bool {
    view.store(cx).session(id).is_some_and(|session| {
        let session = session.read(cx);
        session.is_running()
            && (session.kind == Kind::Agent || session.running_agent.is_some())
            && (session.remote.is_some()
                || crate::terminal::now_ms()
                    .saturating_sub(session.terminal.activity.last_output.load(std::sync::atomic::Ordering::Acquire))
                    < 2 * 3600 * 1000)
    })
}

fn stopped_by_closing(view: &WorkspaceView, id: &str, cx: &App) -> Option<String> {
    let mode = settings::get(cx).tabs.confirm_close;
    if mode != ConfirmClose::Never && running_agent(view, id, cx) {
        return Some("The agent".into());
    }
    let session = view.store(cx).session(id).filter(|_| mode == ConfirmClose::Programs)?.read(cx);
    session.program().filter(|_| session.is_running()).map(String::from)
}

pub fn closes_terminal_as_tab(view: &WorkspaceView, id: &str, cx: &App) -> bool {
    crate::uplink::is_mirror(id)
        || settings::get(cx).tabs.confirm_close == ConfirmClose::Programs && stopped_by_closing(view, id, cx).is_some()
}

pub fn close_tab(view: &mut WorkspaceView, id: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let skip = view.store(cx).skip_close_confirm_until > crate::terminal::now_ms();
    let id = id.to_string();
    let finish = |view: &mut WorkspaceView, id: &str, window: &mut Window, cx: &mut Context<WorkspaceView>| {
        if crate::uplink::is_mirror(id) {
            return crate::uplink::remote_actions::tab_action(
                &view.workspace,
                id,
                crate::uplink::protocol::TabAction::Close,
                cx,
            );
        }
        store::store(cx).update(cx, |store, cx| store.close_tab(id, cx));
        view.focus_current(window, cx);
    };
    let Some(running) = stopped_by_closing(view, &id, cx).filter(|_| !skip) else {
        finish(view, &id, window, cx);
        return;
    };
    let title = view.store(cx).session(&id).map(|session| session.read(cx).display_title()).unwrap_or_default();
    let answer = window.prompt(
        PromptLevel::Warning,
        &format!("Close {title}?"),
        Some(&match crate::uplink::is_mirror(&id) {
            true => format!("{running} is still running on the other computer and will be stopped."),
            false => format!("{running} is still running and will be stopped."),
        }),
        &["Close", "Close and Don't Ask for 1 Hour", "Cancel"],
        cx,
    );
    cx.spawn_in(window, async move |this, cx| {
        let Ok(choice) = answer.await else { return };
        if choice == 2 {
            return;
        }
        let _ = this.update_in(cx, |view, window, cx| {
            if choice == 1 {
                let until = crate::terminal::now_ms() + 3600 * 1000;
                store::store(cx).update(cx, |store, _| store.skip_close_confirm_until = until);
            }
            finish(view, &id, window, cx);
        });
    })
    .detach();
}

fn close(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if crate::panel::close_focused(view, window, cx) {
        return;
    }
    if view.file_shown(cx) {
        crate::file_view::close_active(view, window, cx);
        return;
    }
    if let Some(id) = view.state(cx).and_then(|state| state.selected_tab()).map(String::from) {
        close_tab(view, &id, window, cx);
    }
}

pub fn close_project(view: &mut WorkspaceView, path: &Path, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if remote(view, cx) {
        crate::uplink::remote_actions::close_project(view, path, window, cx);
        return;
    }
    let Some(project) = view.state(cx).and_then(|state| state.project(path)).cloned() else { return };
    if project.is_scratch() {
        return;
    }
    if project.away().is_some() {
        remove_project(&view.workspace.clone(), path, cx);
        view.focus_current(window, cx);
        return;
    }
    let agents = project.tabs.iter().any(|id| running_agent(view, id, cx));
    let tabs = || project.tabs.iter().chain(&project.terminals);
    let running = tabs().any(|id| stopped_by_closing(view, id, cx).is_some());
    let path = path.to_path_buf();
    let finish = move |view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>| {
        remove_project(&view.workspace.clone(), &path, cx);
        view.focus_current(window, cx);
    };
    if !running {
        finish(view, window, cx);
        return;
    }
    let answer = window.prompt(
        PromptLevel::Warning,
        &format!("Close {}?", project.display_name()),
        Some(if agents { "Its running agents will be stopped." } else { "Its running programs will be stopped." }),
        &["Close Project", "Cancel"],
        cx,
    );
    cx.spawn_in(window, async move |this, cx| {
        if answer.await == Ok(0) {
            let _ = this.update_in(cx, |view, window, cx| finish(view, window, cx));
        }
    })
    .detach();
}

pub fn remove_project(workspace: &str, path: &Path, cx: &mut App) {
    take_project_out(workspace, path, cx);
    if let Some((key, uplink)) = crate::uplink::place::split(path).map(|(key, _)| key).zip(crate::uplink::uplink(cx)) {
        cx.defer(move |cx| uplink.update(cx, |uplink, cx| uplink.sync_remotes(&key, cx)));
    }
}

fn take_project_out(workspace: &str, path: &Path, cx: &mut App) {
    store::store(cx).update(cx, |store, cx| {
        let ids: Vec<String> = store
            .workspace(workspace)
            .and_then(|state| state.project(path))
            .map(|project| project.tabs.iter().chain(&project.terminals).cloned().collect())
            .unwrap_or_default();
        for id in ids {
            store.close_tab(&id, cx);
        }
        let leaving = store.workspace(workspace).and_then(|state| state.project(path)).cloned();
        store.remember(&leaving);
        if let Some(state) = store.workspace_mut(workspace) {
            state.projects.retain(|project| project.path != path);
            if matches!(&state.selected, Some(Selected::Project(selected)) if *selected == path) {
                state.selected = None;
            }
        }
        store.changed(cx);
    });
}

pub fn begin_rename(view: &mut WorkspaceView, target: Rename, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if matches!(&target, Rename::Tab(id) if !crate::uplink::remote_actions::changes_tab(&view.workspace, id, cx)) {
        return;
    }
    let current = match &target {
        Rename::Project(path) => view
            .state(cx)
            .and_then(|state| state.project(path))
            .and_then(|project| project.name.clone())
            .unwrap_or_else(|| {
                view.state(cx)
                    .and_then(|state| state.project(path))
                    .map(|project| project.display_name())
                    .unwrap_or_default()
            }),
        Rename::Tab(id) => {
            view.store(cx).session(id).map(|session| session.read(cx).display_title()).unwrap_or_default()
        }
    };
    let input = cx.new(|cx| {
        let mut input = TextInput::new("", cx);
        input.set_text(&current, cx);
        input
    });
    cx.subscribe_in(&input, window, |view, _, event, window, cx| match event {
        InputEvent::Submit => finish_rename(view, true, window, cx),
        InputEvent::Cancel => finish_rename(view, false, window, cx),
        _ => {}
    })
    .detach();
    window.focus(&input.focus_handle(cx), cx);
    let focus = input.read(cx).focus_handle(cx);
    cx.on_blur(&focus, window, |view, window, cx| finish_rename(view, true, window, cx)).detach();
    view.rename = Some((target, input));
    cx.notify();
}

fn finish_rename(view: &mut WorkspaceView, apply: bool, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some((target, input)) = view.rename.take() else { return };
    if apply {
        let text = input.read(cx).text.clone();
        rename(&view.workspace.clone(), &target, &text, cx);
    }
    view.focus_current(window, cx);
    cx.notify();
}

pub fn rename(workspace: &str, target: &Rename, text: &str, cx: &mut App) {
    let mirrored = matches!(target, Rename::Tab(id) if crate::uplink::is_mirror(id));
    let remote = store::store(cx).read(cx).workspace(workspace).is_some_and(|state| state.host.is_some());
    if remote || mirrored {
        crate::uplink::remote_actions::rename(workspace, target, text, cx);
        return;
    }
    let text = text.trim().to_string();
    let name = (!text.is_empty()).then_some(text);
    store::store(cx).update(cx, |store, cx| {
        match target {
            Rename::Project(path) => {
                if let Some(project) = store.workspace_mut(workspace).and_then(|state| state.project_mut(path)) {
                    let folder = store::Project::new(project.path.clone()).display_name();
                    project.name = name.filter(|name| *name != folder);
                }
            }
            Rename::Tab(id) => {
                if let Some(session) = store.sessions.get(id) {
                    session.update(cx, |session, cx| {
                        session.name = None;
                        let automatic = session.display_title();
                        session.name = name.filter(|name| *name != automatic);
                        cx.notify();
                    });
                }
            }
        }
        store.changed(cx);
    });
}

pub fn move_tab(
    view: &mut WorkspaceView,
    id: &str,
    project: &Path,
    before: Option<String>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    if remote(view, cx) {
        return;
    }
    let from = view.state(cx).and_then(|state| state.project_of(id)).map(|project| project.path.clone());
    let own = from.as_deref() == Some(project);
    if !own && (crate::uplink::is_mirror(id) || crate::uplink::place::is_away(project)) {
        return;
    }
    let workspace = view.workspace.clone();
    let id = id.to_string();
    let project = project.to_path_buf();
    store::store(cx).update(cx, |store, cx| {
        let Some(source) = store.workspaces.iter().position(|state| state.project_of(&id).is_some()) else { return };
        let Some(source_project) = store.workspaces[source].project_of(&id) else { return };
        let source_tabs = source_project.tabs.clone();
        let source_parents = crate::subagents::parents(store, &source_tabs, cx);
        if source_parents.get(&id).is_some_and(|parent| source_tabs.contains(parent)) {
            return;
        }
        let moved = crate::subagents::family(&source_tabs, &source_parents, &id);
        let target_tabs = store
            .workspace(&workspace)
            .and_then(|state| state.project(&project))
            .map(|target| target.tabs.clone())
            .unwrap_or_default();
        let target_parents = crate::subagents::parents(store, &target_tabs, cx);
        let before = before.map(|before| crate::subagents::root(&target_tabs, &target_parents, &before));
        if before.as_ref().is_some_and(|before| moved.contains(before)) {
            return;
        }
        let Some(source_project) = store.workspaces[source].project_of_mut(&id) else { return };
        let source_path = source_project.path.clone();
        let panel = source_project.terminals.contains(&id);
        source_project.tabs.retain(|tab| !moved.contains(tab));
        source_project.terminals.retain(|tab| *tab != id);
        if source_project.active_tab.as_ref().is_some_and(|tab| moved.contains(tab)) {
            source_project.active_tab = source_project.tabs.first().cloned();
        }
        if source_project.active_terminal.as_deref() == Some(&id) {
            source_project.active_terminal = source_project.terminals.first().cloned();
        }
        if source_project.terminals.is_empty() {
            source_project.terminal_shown = false;
        }
        let Some(target) = store.workspace_mut(&workspace).and_then(|state| state.project_mut(&project)) else {
            return;
        };
        if panel {
            target.terminals.push(id.clone());
            target.active_terminal = Some(id.clone());
            target.terminal_shown = true;
        } else {
            let index = before
                .and_then(|before| target.tabs.iter().position(|tab| *tab == before))
                .unwrap_or(target.tabs.len());
            target.tabs.splice(index..index, moved.iter().cloned());
        }
        let cwd = target.cwd();
        let order = target.tabs.clone();
        for tab in &moved {
            if let Some(session) = store.sessions.get(tab) {
                session.update(cx, |session, _| session.project = cwd.clone());
            }
        }
        if let Some(state) = store.workspace_mut(&workspace) {
            for tab in &moved {
                regroup(&mut state.layouts, tab, &order, source_path == project);
            }
        }
        store.changed(cx);
    });
    view.focus_current(window, cx);
}

fn regroup(layouts: &mut Vec<crate::persist::Layout>, id: &str, order: &[String], same_project: bool) {
    let Some(index) = crate::splits::group(layouts, id) else { return };
    let members = crate::splits::tabs(&layouts[index]);
    let ordered: Vec<String> = order.iter().filter(|tab| members.contains(tab)).cloned().collect();
    let start = order.iter().position(|tab| members.contains(tab)).unwrap_or(0);
    let together = order.get(start..start + ordered.len()).is_some_and(|span| span == ordered.as_slice());
    if same_project && together && ordered.len() == members.len() {
        crate::splits::permute(layouts, &ordered);
    } else {
        crate::splits::remove(layouts, id);
    }
}

pub fn move_project(view: &mut WorkspaceView, from: &Path, to: &Path, cx: &mut Context<WorkspaceView>) {
    if remote(view, cx) {
        return;
    }
    let workspace = view.workspace.clone();
    store::store(cx).update(cx, |store, cx| {
        let Some(state) = store.workspace_mut(&workspace) else { return };
        let Some(index) = state.projects.iter().position(|project| project.path == from) else { return };
        let project = state.projects.remove(index);
        let target = state.projects.iter().position(|project| project.path == to).unwrap_or(state.projects.len());
        state.projects.insert(target, project);
        store.changed(cx);
    });
}

pub fn move_project_to_workspace(
    view: &mut WorkspaceView,
    path: &Path,
    target: Option<String>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    if remote(view, cx) {
        return;
    }
    let source = view.workspace.clone();
    let path = path.to_path_buf();
    let move_to = move |target: String, cx: &mut App| {
        store::store(cx).update(cx, |store, cx| {
            let Some(state) = store.workspace_mut(&source) else { return };
            let Some(index) = state.projects.iter().position(|project| project.path == path) else { return };
            let project = state.projects.remove(index);
            if matches!(&state.selected, Some(Selected::Project(selected)) if *selected == path) {
                state.selected = None;
            }
            if let Some(selected) = state.selected_tab().map(String::from)
                && project.tabs.contains(&selected)
            {
                state.selected = None;
            }
            if let Some(destination) = store.workspace_mut(&target) {
                destination.projects.push(project);
            }
            store.apply_settings(cx);
            store.changed(cx);
        });
        crate::window::open(&target, cx);
    };
    match target {
        Some(target) => move_to(target, cx),
        None => prompt(view, "new workspace", "", window, cx, move |name, _, _, cx| {
            if name.is_empty() {
                return;
            }
            let id = store::store(cx).update(cx, |store, cx| {
                let workspace = Workspace::new(&name);
                let id = workspace.id.clone();
                store.workspaces.push(workspace);
                store.changed(cx);
                id
            });
            move_to(id, cx);
        }),
    }
}

pub fn workspace_menu(view: &WorkspaceView, cx: &App) -> Vec<Item> {
    let mut items = vec![Item::Header("Workspaces".into())];
    for workspace in view.store(cx).workspaces.iter() {
        let id = workspace.id.clone();
        let label = if workspace.id == view.workspace {
            format!("● {}", workspace.name)
        } else if workspace.closed {
            format!("  {} (closed)", workspace.name)
        } else {
            format!("  {}", workspace.name)
        };
        items.push(menu::action(label, move |_, _, cx| {
            let id = id.clone();
            cx.defer(move |cx| {
                crate::window::open(&id, cx);
            });
        }));
    }
    items.extend(crate::uplink::sidebar::workspace_menu_items(view, cx));
    items.push(Item::Separator);
    if remote(view, cx) {
        items.extend(crate::uplink::remote_actions::workspace_menu(view, cx));
        return items;
    }
    items.push(menu::command("Open Project…", "open_project", cx));
    items.push(menu::command("Nucleus", "toggle_nucleus", cx));
    items.push(menu::command("New Workspace…", "new_workspace", cx));
    items.push(menu::command("Rename Workspace…", "rename_workspace", cx));
    items.push(menu::command("Delete Workspace…", "delete_workspace", cx));
    if let Some(workspace) = view.state(cx) {
        let on = workspace.notifications.unwrap_or(true);
        let id = workspace.id.clone();
        items.push(Item::Separator);
        items.push(menu::action(notifications_label(on), move |_, _, cx| set_workspace_notifications(&id, !on, cx)));
        if crate::uplink::Uplink::enabled(cx) {
            let shared = crate::uplink::workspace_shared(workspace, cx);
            let id = workspace.id.clone();
            items.push(share_item(shared, None, move |_, _, cx| set_workspace_shared(&id, !shared, cx)));
        }
    }
    items
}

fn share_item(
    on: bool,
    off: Option<&'static str>,
    run: impl Fn(&mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>) + 'static,
) -> Item {
    let label = format!("{} Share over Uplink", icons::checkbox(on));
    match off {
        Some(reason) => Item::Off { label: label.into(), detail: reason.into() },
        None => menu::action(label, run),
    }
}

pub fn set_workspace_shared(id: &str, on: bool, cx: &mut App) {
    store::store(cx).update(cx, |store, cx| {
        if let Some(workspace) = store.workspace_mut(id) {
            workspace.uplink = Some(on);
        }
        store.changed(cx);
    });
}

pub fn set_project_shared(workspace: &str, path: &Path, on: bool, cx: &mut App) {
    store::store(cx).update(cx, |store, cx| {
        if let Some(project) = store.workspace_mut(workspace).and_then(|state| state.project_mut(path)) {
            project.uplink = Some(on);
        }
        store.changed(cx);
    });
}

pub fn notifications_label(on: bool) -> String {
    format!("{} Notifications", icons::checkbox(on))
}

pub fn set_workspace_notifications(id: &str, on: impl Into<Option<bool>>, cx: &mut App) {
    let on = on.into();
    store::store(cx).update(cx, |store, cx| {
        if let Some(workspace) = store.workspace_mut(id) {
            workspace.notifications = on;
        }
        store.changed(cx);
    });
}

pub fn set_project_notifications(workspace: &str, path: &Path, on: impl Into<Option<bool>>, cx: &mut App) {
    let on = on.into();
    store::store(cx).update(cx, |store, cx| {
        if let Some(project) = store.workspace_mut(workspace).and_then(|state| state.project_mut(path)) {
            project.notifications = on;
        }
        store.changed(cx);
    });
}

pub fn set_tab_notifications(id: &str, on: impl Into<Option<bool>>, cx: &mut App) {
    let on = on.into();
    if let Some(session) = store::store(cx).read(cx).session(id).cloned() {
        session.update(cx, |session, cx| {
            session.notifications = on;
            cx.notify();
        });
    }
    store::store(cx).update(cx, |store, cx| {
        if crate::uplink::is_mirror(id) {
            store.keep_notifications(id, on);
        }
        store.changed(cx);
    });
}

pub fn add_menu(cx: &App) -> Vec<Item> {
    vec![
        menu::command("New Shell", "new_shell", cx),
        menu::command("New Agent", "new_agent", cx),
        menu::command("New Tab…", "new_tab_picker", cx),
        menu::command("New Tab Without Project…", "new_tab_without_project", cx),
        menu::command("New Terminal", "new_terminal", cx),
        menu::command("Open Project…", "open_project", cx),
    ]
}

pub fn color_project(workspace: &str, path: &Path, color: Option<crate::theme::ItemColor>, cx: &mut App) {
    store::store(cx).update(cx, |store, cx| {
        if let Some(project) = store.workspace_mut(workspace).and_then(|state| state.project_mut(path)) {
            project.color = color;
        }
        store.changed(cx);
    });
}

pub fn move_items(view: &WorkspaceView, path: &Path, cx: &App) -> Vec<Item> {
    let holds = |workspace: &Workspace| crate::uplink::place::is_away(path) && workspace.project(path).is_some();
    let others = view.store(cx).workspaces.iter().filter(|workspace| workspace.id != view.workspace);
    let moved = |label: String, id: Option<String>| {
        let target = path.to_path_buf();
        menu::action(label, move |view, window, cx| move_project_to_workspace(view, &target, id.clone(), window, cx))
    };
    let mut items = vec![Item::Header("Move to workspace".into())];
    items.extend(
        others
            .filter(|workspace| !holds(workspace))
            .map(|workspace| moved(format!("  {}", workspace.name), Some(workspace.id.clone()))),
    );
    items.push(moved("  New Workspace…".into(), None));
    items
}

pub fn project_menu(view: &WorkspaceView, path: &Path, cx: &App) -> Vec<Item> {
    if away(view, path, cx) {
        return crate::uplink::remote_actions::project_menu(view, path, cx);
    }
    let project = view.state(cx).and_then(|state| state.project(path)).cloned().unwrap_or_default();
    let target = path.to_path_buf();
    let mut items = Vec::new();
    {
        let target = target.clone();
        items.push(menu::action("New Terminal", move |view, window, cx| new_terminal_in(view, &target, window, cx)));
    }
    {
        let target = target.clone();
        items.push(menu::action("New Tab…", move |view, window, cx| picker(view, &target, window, cx)));
    }
    items.push(Item::Separator);
    {
        let target = target.clone();
        items.push(menu::action("Rename…", move |view, window, cx| {
            begin_rename(view, Rename::Project(target.clone()), window, cx)
        }));
    }
    {
        let target = target.clone();
        items.push(Item::Colors {
            current: project.color,
            run: Rc::new(move |color, view, _, cx| color_project(&view.workspace.clone(), &target, color, cx)),
        });
    }
    items.extend(move_items(view, path, cx));
    items.push(Item::Separator);
    {
        let target = target.clone();
        items.push(menu::action(reveal_label(), move |_, _, cx| cx.reveal_path(&target)));
    }
    items.push(menu::copy("Copy Path", target.to_string_lossy()));
    items.push(Item::Separator);
    {
        let on = project.notifications.or(view.state(cx).and_then(|state| state.notifications)).unwrap_or(true);
        let (workspace, target) = (view.workspace.clone(), target.clone());
        items.push(menu::action(notifications_label(on), move |_, _, cx| {
            set_project_notifications(&workspace, &target, !on, cx)
        }));
    }
    if crate::uplink::Uplink::enabled(cx) {
        let shared = crate::uplink::project_shared(path, cx);
        let (workspace, share_target) = (view.workspace.clone(), target.clone());
        let off = crate::uplink::sharing::reason(view.state(cx), None);
        items.push(share_item(shared, off, move |_, _, cx| {
            let (workspace, share_target) = (workspace.clone(), share_target.clone());
            set_project_shared(&workspace, &share_target, !shared, cx);
        }));
    }
    items.push(menu::action("Project Settings…", {
        let target = target.clone();
        move |view, window, cx| crate::settings_view::git::show_project(view, &target, window, cx)
    }));
    items.push(menu::action("Close Project", move |view, window, cx| close_project(view, &target, window, cx)));
    items
}

pub fn set_tab_shared(id: &str, on: bool, cx: &mut App) {
    if let Some(session) = store::store(cx).read(cx).session(id).cloned() {
        session.update(cx, |session, cx| {
            session.uplink = Some(on);
            cx.notify();
        });
    }
    store::store(cx).update(cx, |store, cx| store.changed(cx));
}

pub fn tab_menu(view: &WorkspaceView, id: &str, cx: &App) -> Vec<Item> {
    if crate::uplink::is_mirror(id) {
        return crate::uplink::remote_actions::tab_menu(view, id, cx);
    }
    let color = view.store(cx).session(id).and_then(|session| session.read(cx).color);
    let grouped = view.state(cx).is_some_and(|state| crate::splits::group(&state.layouts, id).is_some());
    let mut items = Vec::new();
    {
        let id = id.to_string();
        items.push(menu::action("Rename…", move |view, window, cx| {
            begin_rename(view, Rename::Tab(id.clone()), window, cx)
        }));
    }
    {
        let id = id.to_string();
        items.push(Item::Colors {
            current: color,
            run: Rc::new(move |color, view, _, cx| {
                if let Some(session) = view.store(cx).session(&id).cloned() {
                    session.update(cx, |session, cx| {
                        session.color = color;
                        cx.notify();
                    });
                }
                store::store(cx).update(cx, |store, cx| store.changed(cx));
            }),
        });
    }
    if crate::splits_view::can_join(view, id, cx) {
        let id = id.to_string();
        items.push(Item::Separator);
        items.push(menu::action("Split with Shown Tab", move |view, window, cx| {
            crate::splits_view::toggle(view, &id, window, cx)
        }));
    }
    if grouped {
        items.push(Item::Separator);
        let (detach, unsplit) = (id.to_string(), id.to_string());
        items.push(menu::action("Remove from Split", move |view, window, cx| {
            crate::splits_view::detach(view, &detach, window, cx)
        }));
        items.push(menu::action("Unsplit All", move |view, window, cx| {
            crate::splits_view::unsplit(view, &unsplit, window, cx)
        }));
    }
    items.push(Item::Separator);
    if view.state(cx).and_then(|state| state.project_of(id)).is_some_and(|project| !project.is_scratch()) {
        let id = id.to_string();
        items.push(menu::action("Move Out of Project", move |view, window, cx| {
            move_tab(view, &id, Path::new(""), None, window, cx)
        }));
    }
    {
        let on = view.store(cx).notifies(id, cx);
        let tab = id.to_string();
        items.push(menu::action(notifications_label(on), move |_, _, cx| set_tab_notifications(&tab, !on, cx)));
    }
    if crate::uplink::Uplink::enabled(cx) {
        let shared = crate::uplink::shared(id, cx);
        let tab = id.to_string();
        let state = view.store(cx).workspace_of(id);
        let project = state.and_then(|state| state.project_of(id));
        let off = crate::uplink::sharing::reason(state, project.and_then(|project| project.uplink));
        items.push(share_item(shared, off, move |_, _, cx| set_tab_shared(&tab, !shared, cx)));
    }
    if crate::uplink::computers::hands_over(view, id, cx) {
        let tab = id.to_string();
        items.push(menu::action("Hand Over to Another Computer…", move |view, window, cx| {
            crate::uplink::computers::hand_over(view, &tab, window, cx)
        }));
    }
    let id = id.to_string();
    items.push(menu::action("Close Tab", move |view, window, cx| close_tab(view, &id, window, cx)));
    items
}

pub fn terminal_menu(view: &WorkspaceView, id: &str, target: Option<Target>, cx: &App) -> Vec<Item> {
    let mut items = Vec::new();
    match target {
        Some(Target::Url(url)) => {
            items.push(menu::copy("Copy Link", url.clone()));
            items.push(menu::action("Open Link", move |_, _, cx| cx.open_url(&url)));
            items.push(Item::Separator);
        }
        Some(Target::File(path, line)) => {
            items.push(menu::copy("Copy Path", crate::paths::text(&path)));
            let reveal = path.clone();
            if !view.selected_session(cx).is_some_and(|session| session.read(cx).remote.is_some()) {
                items.push(menu::action(reveal_label(), move |_, _, cx| cx.reveal_path(&reveal)));
            }
            items.push(menu::action("Open File", move |view, window, cx| view.open_path(&path, line, window, cx)));
            items.push(Item::Separator);
        }
        Some(Target::Folder(path)) => {
            items.push(menu::copy("Copy Path", crate::paths::text(&path)));
            items
                .push(menu::action("Open Folder", move |view, window, cx| crate::files::open(view, &path, window, cx)));
            items.push(Item::Separator);
        }
        None => {}
    }
    if view.store(cx).session(id).is_some_and(|session| session.read(cx).terminal.selection_text().is_some()) {
        items.push(menu::command("Copy", "copy", cx));
    }
    items.push(menu::offered(view, "Paste", "paste", cx));
    items.push(menu::command("Select All", "select_all", cx));
    items.push(Item::Separator);
    items.push(menu::command("Find", "find", cx));
    items.push(menu::offered(view, "Clear", "clear", cx));
    if view
        .state(cx)
        .and_then(|state| state.project_of(id))
        .is_some_and(|project| project.tabs.iter().any(|tab| tab == id))
    {
        items.push(Item::Separator);
        items.push(menu::offered(view, "Split Right", "split_right", cx));
        items.push(menu::offered(view, "Split Down", "split_down", cx));
    }
    items.push(Item::Separator);
    items.extend(tab_menu(view, id, cx));
    items
}

pub fn history_menu(conversation: &Conversation) -> Vec<Item> {
    let (resume, reveal) = (conversation.clone(), conversation.cwd.clone());
    vec![
        menu::action("Resume", move |view, window, cx| resume_anywhere(view, resume.clone(), window, cx)),
        Item::Separator,
        menu::copy("Copy Title", conversation.title.clone()),
        menu::copy("Copy Conversation ID", conversation.id.clone()),
        menu::copy("Copy Path", crate::paths::text(&conversation.cwd)),
        menu::action(reveal_label(), move |_, _, cx| cx.reveal_path(&reveal)),
    ]
}

pub fn in_window(
    workspace: &str,
    cx: &mut App,
    run: impl FnOnce(&mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>) + 'static,
) -> bool {
    let Some(handle) = store::store(cx).read(cx).windows.get(workspace).copied() else { return false };
    cx.defer(move |cx| {
        let _ = handle.update(cx, run);
    });
    true
}

pub fn alert(workspace: &str, title: &str, detail: String, cx: &mut App) {
    let Some(handle) = store::store(cx).read(cx).windows.get(workspace).copied() else { return };
    let title = title.to_string();
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| {
            drop(window.prompt(PromptLevel::Warning, &title, Some(&detail), &["OK"], cx));
        });
    });
}

pub fn drop_folders(
    view: &mut WorkspaceView,
    paths: &ExternalPaths,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    for path in paths.paths().iter().filter(|path| path.is_dir()) {
        open_folder(view, path.clone(), window, cx);
    }
}

pub fn request_quit(cx: &mut App) {
    leave(cx, false);
}

pub fn request_restart(cx: &mut App) {
    leave(cx, true);
}

fn working_agents(cx: &App) -> usize {
    let store = store::store(cx).read(cx);
    store.sessions.values().filter(|session| session.read(cx).is_agent_at_work()).count()
}

fn will_stop(working: usize) -> String {
    let (agents, are, their) = if working == 1 { ("agent", "is", "its") } else { ("agents", "are", "their") };
    format!("{working} {agents} {are} working and will stop in the middle of {their} work.")
}

fn leave(cx: &mut App, restart: bool) {
    let finish = if restart { crate::instance::restart } else { crate::instance::quit };
    if !cx.has_global::<store::StoreHandle>() {
        finish(cx);
        return;
    }
    let handles: Vec<_> = store::store(cx).read(cx).windows.values().copied().collect();
    for handle in &handles {
        let _ = handle.update(cx, |view, _, cx| crate::file_view::autosave_all(view, cx));
    }
    let dirty: Vec<_> = handles
        .iter()
        .copied()
        .filter(|handle| handle.read(cx).is_ok_and(|view| crate::file_view::any_dirty(view, cx)))
        .collect();
    let working = working_agents(cx);
    let asks = settings::get(cx).confirm_quit.asks(working, restart);
    let active = cx.active_window().and_then(|window| window.downcast::<WorkspaceView>());
    let asked = active.filter(|active| handles.contains(active)).or(handles.first().copied()).filter(|_| asks);
    let Some(first) = dirty.first().copied().or(asked) else {
        finish(cx);
        return;
    };
    let stops = (asks && working > 0).then(|| will_stop(working));
    let unsaved = (!dirty.is_empty()).then(|| "Some files have unsaved changes.".to_string());
    let detail = unsaved.into_iter().chain(stops).collect::<Vec<_>>().join(" ");
    let verb = if restart { "Restart" } else { "Quit" };
    let (title, buttons) = if dirty.is_empty() {
        (format!("{verb} Nucli?"), vec![verb, "Cancel"])
    } else {
        ("Save changes before quitting?".to_string(), vec!["Save All", "Don't Save", "Cancel"])
    };
    let cancel = buttons.len() - 1;
    let answer = first.update(cx, |_, window, cx| {
        window.activate_window();
        window.prompt(
            PromptLevel::Warning,
            &title,
            Some(&detail).filter(|detail| !detail.is_empty()).map(String::as_str),
            &buttons,
            cx,
        )
    });
    let Ok(answer) = answer else { return };
    cx.spawn(async move |cx| {
        let Ok(choice) = answer.await else { return };
        if choice == cancel {
            return;
        }
        for handle in dirty.into_iter().filter(|_| choice == 0) {
            let Ok(saved) = handle.update(cx, |view, _, cx| crate::file_view::save_all(view, cx)) else { continue };
            let unsaved = saved.await;
            if !unsaved.is_empty() {
                let _ = handle.update(cx, |_, window, cx| crate::file_view::tell_unsaved(&unsaved, window, cx));
                return;
            }
        }
        cx.update(finish);
    })
    .detach();
}

pub fn close_workspace_window(id: &str, window: &mut Window, cx: &mut App) {
    let store = store::store(cx);
    let running = store.read(cx).workspace(id).is_some_and(|state| {
        state
            .all_projects()
            .flat_map(|project| project.tabs.iter().chain(&project.terminals))
            .any(|tab| store.read(cx).session(tab).is_some_and(|session| session.read(cx).is_running()))
    });
    let view = window.root::<WorkspaceView>().flatten();
    if let Some(view) = &view {
        view.update(cx, |view, cx| {
            crate::settings_view::commit_all(view, cx);
            crate::file_view::autosave_all(view, cx);
        });
    }
    let dirty = view.as_ref().is_some_and(|view| crate::file_view::any_dirty(view.read(cx), cx));
    let id = id.to_string();
    let finish = move |window: &mut Window, cx: &mut App| {
        store::store(cx).update(cx, |store, cx| store.close_workspace(&id, cx));
        window.remove_window();
        cx.defer(|cx| {
            if store::store(cx).read(cx).windows.is_empty() {
                crate::instance::quit(cx);
            }
        });
    };
    let quits = store.read(cx).windows.len() == 1 && settings::get(cx).confirm_quit.asks(0, false);
    if !running && !dirty && !quits {
        finish(window, cx);
        return;
    }
    let handle = window.window_handle();
    if dirty {
        let answer = window.prompt(
            PromptLevel::Warning,
            "Save changes before closing this workspace?",
            Some("Some files have unsaved changes."),
            &["Save All", "Don't Save", "Cancel"],
            cx,
        );
        cx.spawn(async move |cx| {
            let Ok(choice) = answer.await else { return };
            if choice == 2 {
                return;
            }
            let unsaved = match view.filter(|_| choice == 0) {
                Some(view) => view.update(cx, |view, cx| crate::file_view::save_all(view, cx)).await,
                None => Vec::new(),
            };
            let _ = handle.update(cx, |_, window, cx| {
                if unsaved.is_empty() {
                    finish(window, cx);
                } else {
                    crate::file_view::tell_unsaved(&unsaved, window, cx);
                }
            });
        })
        .detach();
        return;
    }
    let answer = window.prompt(
        PromptLevel::Info,
        "Close this workspace?",
        Some("Its tabs are saved and come back when the workspace is reopened."),
        &["Close Workspace", "Cancel"],
        cx,
    );
    cx.spawn(async move |cx| {
        if answer.await == Ok(0) {
            let _ = handle.update(cx, |_, window, cx| finish(window, cx));
        }
    })
    .detach();
}

fn import_theme(window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let workspace = cx.entity().read(cx).workspace.clone();
    let receiver = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some("Import".into()),
    });
    cx.spawn_in(window, async move |_, cx| {
        let Ok(Ok(Some(paths))) = receiver.await else { return };
        let dir = crate::paths::themes_dir();
        let results: Vec<Result<String, String>> = cx
            .background_spawn(async move { paths.iter().map(|path| crate::theme::install(path, &dir)).collect() })
            .await;
        let _ = cx.update(|window, cx| {
            crate::theme::reload(cx);
            if let Some(name) = results.iter().rev().find_map(|result| result.as_ref().ok()).cloned() {
                settings::pick_theme(&workspace, &name, cx);
            }
            let errors: Vec<&str> =
                results.iter().filter_map(|result| result.as_ref().err()).map(String::as_str).collect();
            if !errors.is_empty() {
                drop(window.prompt(PromptLevel::Warning, "Theme not imported", Some(&errors.join("\n")), &["OK"], cx));
            }
        });
    })
    .detach();
}

fn new_workspace(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    prompt(view, "new workspace", "", window, cx, |name, _, _, cx| {
        if name.is_empty() {
            return;
        }
        let id = store::store(cx).update(cx, |store, cx| {
            let workspace = Workspace::new(&name);
            let id = workspace.id.clone();
            store.workspaces.push(workspace);
            store.changed(cx);
            id
        });
        cx.defer(move |cx| {
            crate::window::open(&id, cx);
        });
    });
}

fn rename_workspace(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if remote(view, cx) {
        crate::uplink::remote_actions::rename_workspace(view, window, cx);
        return;
    }
    let current = view.state(cx).map(|state| state.name.clone()).unwrap_or_default();
    prompt(view, "rename workspace", &current, window, cx, |name, view, _, cx| {
        if !name.is_empty() {
            set_workspace_name(&view.workspace.clone(), name, cx);
        }
    });
}

pub fn set_workspace_name(id: &str, name: String, cx: &mut App) {
    let handle = store::store(cx).update(cx, |store, cx| {
        if let Some(state) = store.workspace_mut(id) {
            state.name = name.clone();
        }
        store.changed(cx);
        store.windows.get(id).copied()
    });
    settings::rename(id, &name, cx);
    if let Some(handle) = handle {
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, _| window.set_window_title(&name));
        });
    }
}

fn delete_workspace(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if remote(view, cx) {
        return;
    }
    let name = view.state(cx).map(|state| state.name.clone()).unwrap_or_default();
    crate::file_view::autosave_all(view, cx);
    let unsaved =
        if crate::file_view::any_dirty(view, cx) { " Changes you did not save in the file view are lost." } else { "" };
    let answer = window.prompt(
        PromptLevel::Critical,
        &format!("Delete the workspace {name}?"),
        Some(&format!(
            "Its projects are removed from Nucli and its tabs are stopped. Files on disk are not touched.{unsaved}"
        )),
        &["Delete", "Cancel"],
        cx,
    );
    let id = view.workspace.clone();
    cx.spawn_in(window, async move |_, cx| {
        if answer.await != Ok(0) {
            return;
        }
        let _ = cx.update(|window, cx| {
            store::store(cx).update(cx, |store, cx| {
                let ids: Vec<String> = store
                    .workspace(&id)
                    .map(|state| {
                        state
                            .all_projects()
                            .flat_map(|project| project.tabs.iter().chain(&project.terminals).cloned())
                            .chain(state.nucleus.tab.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                for tab in ids {
                    store.close_tab(&tab, cx);
                }
                let leaving = store.workspace(&id).map(|state| state.projects.clone()).unwrap_or_default();
                store.remember(&leaving);
                store.led.retain(|led| led.workspace != id);
                store.workspaces.retain(|state| state.id != id);
                store.windows.remove(&id);
                if store.workspaces.is_empty() {
                    store.workspaces.push(Workspace::new("Personal"));
                }
                store.changed(cx);
            });
            settings::forget(&id, cx);
            window.remove_window();
            cx.defer(|cx| {
                let store = store::store(cx);
                if store.read(cx).windows.is_empty() {
                    let first = store.read(cx).workspaces.first().map(|state| state.id.clone());
                    if let Some(first) = first {
                        crate::window::open(&first, cx);
                    }
                }
            });
        });
    })
    .detach();
}

fn cycle(view: &mut WorkspaceView, delta: i32, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if crate::panel::cycle_focused(view, delta, window, cx) {
        return;
    }
    let Some(state) = view.state(cx) else { return };
    let tabs = state.ordered_tabs();
    if tabs.is_empty() {
        return;
    }
    let current = state.selected_tab().and_then(|id| tabs.iter().position(|tab| tab == id));
    let next = match current {
        Some(index) => (index as i32 + delta).rem_euclid(tabs.len() as i32) as usize,
        None => 0,
    };
    let id = tabs[next].clone();
    view.select_tab(&id, window, cx);
}

fn change_font(view: &WorkspaceView, delta: f32, cx: &mut App) {
    let path = ["font_size"];
    let home = settings::home(&view.workspace, &path, cx);
    if delta == 0.0 {
        settings::reset(home, &path, cx);
        return;
    }
    let size = (settings::of(cx, &view.workspace).font_size + delta).clamp(6.0, 48.0);
    settings::set(home, &path, size.into(), cx);
}

pub fn detect(cx: &mut App, agents_only: bool) {
    let progress = crate::store::begin_progress(if agents_only { "detecting agents" } else { "detecting shells" }, cx);
    cx.spawn(async move |cx| {
        let (agents, shells) =
            cx.background_executor()
                .spawn(async move {
                    (if agents_only { agents::detect_agents() } else { Vec::new() }, agents::detect_shells())
                })
                .await;
        cx.update(|cx| {
            crate::store::finish_progress(progress, cx);
            let known = settings::get(cx).agents.clone();
            for profile in crate::agent_list::unknown(&agents, &known) {
                crate::agent_list::append(profile, cx);
            }
            settings::update(cx, |settings| {
                for shell in shells {
                    if !settings.shells.iter().any(|existing| existing.path == shell.path) {
                        settings.shells.push(shell);
                    }
                }
            });
        });
    })
    .detach();
}

pub fn register(root: Stateful<gpui::Div>, nucleus: bool, cx: &mut Context<WorkspaceView>) -> Stateful<gpui::Div> {
    let root = workspace_tools(shared(root, cx), cx);
    if nucleus { crate::nucleus_view::register(root, cx) } else { normal(root, cx) }
}

fn shared(root: Stateful<gpui::Div>, cx: &mut Context<WorkspaceView>) -> Stateful<gpui::Div> {
    root.on_action(cx.listener(|view, _: &NewWorkspace, window, cx| new_workspace(view, window, cx)))
        .on_action(cx.listener(|view, _: &OpenSettings, window, cx| crate::settings_view::toggle(view, window, cx)))
        .on_action(cx.listener(|view, _: &RenameWorkspace, window, cx| rename_workspace(view, window, cx)))
        .on_action(cx.listener(|view, _: &DeleteWorkspace, window, cx| delete_workspace(view, window, cx)))
        .on_action(
            cx.listener(|view, _: &CommandPalette, window, cx| {
                crate::palettes::command_palette(view, false, window, cx)
            }),
        )
        .on_action(
            cx.listener(|view, _: &ShowCommands, window, cx| crate::palettes::command_palette(view, true, window, cx)),
        )
        .on_action(cx.listener(|view, _: &SelectTheme, window, cx| crate::palettes::themes(view, window, cx)))
        .on_action(cx.listener(|_, _: &ImportTheme, window, cx| import_theme(window, cx)))
        .on_action(cx.listener(|_, _: &OpenThemesFolder, _, cx| {
            let dir = crate::paths::themes_dir();
            let _ = std::fs::create_dir_all(&dir);
            cx.open_with_system(&dir);
        }))
        .on_action(cx.listener(|_, _: &ToggleUplink, _, cx| crate::uplink::Uplink::toggle(cx)))
        .on_action(cx.listener(|view, _: &PairDevice, window, cx| {
            settings::update(cx, |settings| settings.uplink.enabled = true);
            crate::uplink::pairing::show(view, window, cx);
        }))
        .on_action(cx.listener(|_, _: &ToggleFullScreen, window, _| window.toggle_fullscreen()))
        .on_action(cx.listener(|_, _: &Minimize, window, _| window.minimize_window()))
        .on_action(cx.listener(|_, _: &Zoom, window, _| window.zoom_window()))
        .on_action(cx.listener(|view, _: &FontBigger, _, cx| change_font(view, 1.0, cx)))
        .on_action(cx.listener(|view, _: &FontSmaller, _, cx| change_font(view, -1.0, cx)))
        .on_action(cx.listener(|view, _: &FontReset, _, cx| change_font(view, 0.0, cx)))
        .on_action(cx.listener(|_, _: &DetectAgents, _, cx| detect(cx, true)))
        .on_action(cx.listener(|_, _: &DetectShells, _, cx| detect(cx, false)))
        .on_action(cx.listener(|view, _: &ToggleKeepAwake, _, cx| toggle_keep_awake(view, cx)))
        .on_action(cx.listener(|_, _: &ToggleNotifications, _, cx| {
            settings::update(cx, |settings| settings.notifications = !settings.notifications)
        }))
        .on_action(
            cx.listener(|view, _: &ConfigureStatusChips, window, cx| {
                crate::palettes::status_chips(view, 0, window, cx)
            }),
        )
        .on_action(cx.listener(|_, _: &Hide, _, cx| cx.hide()))
        .on_action(cx.listener(|_, _: &HideOthers, _, cx| cx.hide_other_apps()))
        .on_action(cx.listener(|_, _: &ShowAll, _, cx| cx.unhide_other_apps()))
        .on_action(cx.listener(|_, _: &CheckForUpdates, window, cx| crate::update::check_now(window, cx)))
        .on_action(cx.listener(|_, _: &About, window, cx| {
            let detail =
                format!("Version {}\nMIT License. Maple Mono NF font under SIL OFL 1.1.", env!("CARGO_PKG_VERSION"));
            drop(window.prompt(PromptLevel::Info, crate::paths::app_name(), Some(&detail), &["OK"], cx));
        }))
        .on_action(cx.listener(|view, _: &ToggleNucleus, window, cx| crate::nucleus::go_to_chat(view, window, cx)))
        .on_action(cx.listener(|view, _: &ToggleChat, window, cx| crate::nucleus_view::toggle_chat(view, window, cx)))
        .on_action(cx.listener(|view, _: &MarkUp, window, cx| crate::markup::open::mark_up(view, window, cx)))
        .on_action(cx.listener(|view, _: &AddToChat, window, cx| crate::file_view::add_to_chat(view, window, cx)))
        .on_action(cx.listener(|view, _: &CopyChat, _, cx| crate::nucleus_view::copy_chat(view, cx)))
        .on_action(cx.listener(|view, _: &RestartNucleus, window, cx| crate::nucleus::restart(view, false, window, cx)))
        .on_action(cx.listener(|view, _: &TurnNucleusOnOrOff, window, cx| crate::nucleus::toggle(view, window, cx)))
        .on_action(
            cx.listener(|view, _: &NewNucleusConversation, window, cx| crate::nucleus::restart(view, true, window, cx)),
        )
        .on_action(
            cx.listener(|view, _: &PreviousNucleusConversation, window, cx| crate::nucleus::previous(view, window, cx)),
        )
        .on_action(cx.listener(|view, _: &ChooseNucleusAgent, window, cx| crate::nucleus::choose(view, window, cx)))
        .on_action(cx.listener(|view, _: &NucleusMemory, window, cx| {
            crate::memory_view::show(view, view.workspace.clone(), window, cx)
        }))
        .on_action(cx.listener(|view, _: &AskNucleus, window, cx| crate::nucleus::ask(view, window, cx)))
        .on_action(cx.listener(|view, _: &NewNucleusNote, window, cx| crate::nucleus::new_note(view, None, window, cx)))
        .on_action(cx.listener(|view, _: &AttachNote, window, cx| crate::nucleus::attach_note(view, window, cx)))
        .on_action(cx.listener(|view, _: &ShowIdea, window, cx| crate::idea_view::show(view, window, cx)))
        .on_action(
            cx.listener(|view, _: &AnswerIdeaQuestion, window, cx| crate::idea_view::answer_next(view, window, cx)),
        )
        .on_action(cx.listener(|view, _: &NucleusItemActions, window, cx| {
            crate::nucleus_actions::item_actions(view, window, cx)
        }))
        .on_action(cx.listener(|view, _: &NucleusAgentActions, window, cx| {
            crate::nucleus_actions::agent_actions(view, window, cx)
        }))
}

fn workspace_tools(root: Stateful<gpui::Div>, cx: &mut Context<WorkspaceView>) -> Stateful<gpui::Div> {
    root.capture_key_up(cx.listener(|view, _: &gpui::KeyUpEvent, window, cx| hold::release(view, window, cx)))
        .on_modifiers_changed(
            cx.listener(|view, _: &gpui::ModifiersChangedEvent, window, cx| hold::release(view, window, cx)),
        )
        .on_action(cx.listener(|view, _: &NewShell, window, cx| hold::press(view, Launch::Shell, window, cx)))
        .on_action(cx.listener(|view, _: &NewAgent, window, cx| hold::press(view, Launch::Agent, window, cx)))
        .on_action(cx.listener(|view, _: &NewShellPicker, window, cx| choose_launch(view, Launch::Shell, window, cx)))
        .on_action(cx.listener(|view, _: &NewAgentPicker, window, cx| choose_launch(view, Launch::Agent, window, cx)))
        .on_action(cx.listener(|view, _: &NewTabPicker, window, cx| {
            let target = current_target(view, cx);
            picker(view, &target, window, cx)
        }))
        .on_action(cx.listener(|view, _: &NewTabWithoutProject, window, cx| picker(view, Path::new(""), window, cx)))
        .on_action(cx.listener(|view, _: &NewTabInFolder, window, cx| {
            choose_folder(view, window, cx, |path, view, window, cx| {
                let workspace = view.workspace.clone();
                let (owner, path) = store::store(cx).update(cx, |store, cx| store.add_project(&workspace, path, cx));
                if owner == view.workspace {
                    picker(view, &path, window, cx);
                }
            })
        }))
        .on_action(
            cx.listener(|view, _: &OpenProject, window, cx| crate::uplink::computers::open_project(view, window, cx)),
        )
        .on_action(cx.listener(|view, _: &SelectLanguage, window, cx| crate::palettes::languages(view, window, cx)))
        .on_action(cx.listener(|view, _: &crate::commands::GoBack, window, cx| {
            crate::file_view::go_back(view, false, window, cx)
        }))
        .on_action(cx.listener(|view, _: &crate::commands::GoForward, window, cx| {
            crate::file_view::go_back(view, true, window, cx)
        }))
        .on_action(cx.listener(|view, _: &crate::commands::GoToSymbol, window, cx| {
            crate::file_view::symbol_picker(view, None, None, window, cx)
        }))
        .on_action(cx.listener(|view, _: &crate::commands::BrowseFolder, window, cx| {
            let Some(full) = crate::file_view::active_editor(view, cx)
                .filter(|editor| !editor.read(cx).backend.is_remote())
                .map(|editor| editor.read(cx).full.clone())
            else {
                return;
            };
            let parent = full.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
            crate::file_view::dir_picker(parent, Some(full), None, window, cx)
        }))
        .on_action(
            cx.listener(|view, _: &crate::commands::GoToLine, window, cx| {
                crate::file_view::go_to_line(view, window, cx)
            }),
        )
        .on_action(cx.listener(|view, _: &FindInFiles, window, cx| crate::search_view::open(view, false, window, cx)))
        .on_action(cx.listener(|view, _: &ReplaceInFiles, window, cx| crate::search_view::open(view, true, window, cx)))
        .on_action(cx.listener(|view, _: &NextSearchResult, _, cx| crate::search_view::step(view, 1, cx)))
        .on_action(cx.listener(|view, _: &PreviousSearchResult, _, cx| crate::search_view::step(view, -1, cx)))
        .on_action(cx.listener(|view, _: &OpenSettingsFile, window, cx| {
            crate::file_view::open_config(view, crate::paths::settings_file(), None, window, cx)
        }))
        .on_action(cx.listener(|view, _: &OpenKeybindings, window, cx| {
            crate::settings_view::show(view, Some(crate::settings_list::Page::Keybindings), window, cx)
        }))
        .on_action(cx.listener(|view, _: &OpenKeybindingsFile, window, cx| {
            crate::file_view::open_config(view, crate::paths::keybindings_file(), None, window, cx)
        }))
        .on_action(cx.listener(|view, _: &NewTerminal, window, cx| {
            let target = crate::panel::panel_target(view, cx);
            new_terminal_in(view, &target, window, cx)
        }))
        .on_action(cx.listener(|view, _: &ToggleTerminal, window, cx| crate::panel::toggle_terminal(view, window, cx)))
}

fn normal(root: Stateful<gpui::Div>, cx: &mut Context<WorkspaceView>) -> Stateful<gpui::Div> {
    root.on_action(cx.listener(|view, _: &MoveOutOfProject, window, cx| {
        let focused = crate::panel::focused_terminal(view, window, cx);
        let selected = view.state(cx).and_then(|state| state.selected_tab()).map(String::from);
        match focused.or(selected) {
            Some(id) if crate::uplink::is_mirror(&id) => crate::uplink::remote_actions::move_out(view, &id, cx),
            Some(id) => move_tab(view, &id, Path::new(""), None, window, cx),
            None => {}
        }
    }))
    .on_action(cx.listener(|view, _: &Close, window, cx| close(view, window, cx)))
    .on_action(cx.listener(|view, _: &CloseProject, window, cx| {
        if let Some(path) = view.current_project_path(cx) {
            close_project(view, &path, window, cx);
        }
    }))
    .on_action(cx.listener(|view, _: &ProjectSettings, window, cx| {
        if let Some(path) = view.current_project_path(cx).filter(|path| !away(view, path, cx)) {
            crate::settings_view::git::show_project(view, &path, window, cx);
        }
    }))
    .on_action(cx.listener(|view, _: &RenameTab, window, cx| {
        if let Some(id) = view.state(cx).and_then(|state| state.selected_tab()).map(String::from) {
            begin_rename(view, Rename::Tab(id), window, cx);
        }
    }))
    .on_action(cx.listener(|view, _: &NextTab, window, cx| cycle(view, 1, window, cx)))
    .on_action(cx.listener(|view, _: &PreviousTab, window, cx| cycle(view, -1, window, cx)))
    .on_action(
        cx.listener(|_, _: &ToggleLeftDock, _, cx| docks_view::update(cx, |docks| docks.toggle_dock(Dock::Left))),
    )
    .on_action(
        cx.listener(|_, _: &ToggleRightDock, _, cx| docks_view::update(cx, |docks| docks.toggle_dock(Dock::Right))),
    )
    .on_action(cx.listener(|_, _: &ToggleTopDock, _, cx| docks_view::update(cx, |docks| docks.toggle_dock(Dock::Top))))
    .on_action(
        cx.listener(|_, _: &ToggleBottomDock, _, cx| docks_view::update(cx, |docks| docks.toggle_dock(Dock::Bottom))),
    )
    .on_action(cx.listener(|_, _: &ResetLayout, _, cx| docks_view::update(cx, |docks| *docks = Default::default())))
    .on_action(cx.listener(|view, _: &FilterList, window, cx| {
        let docks = &view.store(cx).ui.docks;
        let kind =
            View::ALL.into_iter().filter(|kind| kind.list()).find(|kind| docks.shown(*kind)).unwrap_or(View::Projects);
        docks_view::show(kind, cx);
        if let Some(filter) = view.filters.get(&kind) {
            window.focus(&filter.focus_handle(cx), cx);
        }
    }))
    .on_action(cx.listener(|_, _: &ShowProjects, _, cx| docks_view::show(View::Projects, cx)))
    .on_action(cx.listener(|_, _: &ShowAgents, _, cx| docks_view::show(View::Agents, cx)))
    .on_action(cx.listener(|_, _: &ShowHistory, _, cx| docks_view::show(View::History, cx)))
    .on_action(cx.listener(|_, _: &ShowFiles, _, cx| docks_view::show(View::Files, cx)))
    .on_action(cx.listener(|_, _: &ShowChanges, _, cx| docks_view::show(View::Changes, cx)))
    .on_action(cx.listener(|_, _: &ShowCommits, _, cx| docks_view::show(View::Commits, cx)))
    .on_action(cx.listener(|view, _: &SplitRight, window, cx| crate::splits_view::split(view, true, window, cx)))
    .on_action(cx.listener(|view, _: &SplitDown, window, cx| crate::splits_view::split(view, false, window, cx)))
    .on_action(cx.listener(|view, _: &CloseSplit, window, cx| crate::splits_view::close_split(view, window, cx)))
    .on_action(cx.listener(|view, _: &FocusLeft, window, cx| {
        crate::splits_view::focus(view, crate::splits::Direction::Left, window, cx)
    }))
    .on_action(cx.listener(|view, _: &FocusRight, window, cx| {
        crate::splits_view::focus(view, crate::splits::Direction::Right, window, cx)
    }))
    .on_action(cx.listener(|view, _: &FocusUp, window, cx| {
        crate::splits_view::focus(view, crate::splits::Direction::Up, window, cx)
    }))
    .on_action(cx.listener(|view, _: &FocusDown, window, cx| {
        crate::splits_view::focus(view, crate::splits::Direction::Down, window, cx)
    }))
    .on_action(cx.listener(|view, _: &TabSwitcher, window, cx| crate::switcher::open(view, 1, window, cx)))
    .on_action(cx.listener(|view, _: &TabSwitcherBack, window, cx| crate::switcher::open(view, -1, window, cx)))
}
