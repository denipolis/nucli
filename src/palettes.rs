use std::path::{Path, PathBuf};

use gpui::{App, AppContext, Context, PromptLevel, Window};

use crate::commands::COMMANDS;
use crate::icons;
use crate::palette::{Item, Kind, Palette};
use crate::paths;
use crate::persist::Selected;
use crate::settings;
use crate::settings_list::{Control, SETTINGS};
use crate::store::{self, Launcher};
use crate::ui;
use crate::uplink::mark;
use crate::window::WorkspaceView;

fn select_anywhere(
    view: &mut WorkspaceView,
    workspace: String,
    selected: Selected,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    if workspace == view.workspace {
        view.select(Some(selected), window, cx);
        return;
    }
    cx.defer(move |cx| {
        if let Some(handle) = crate::window::open(&workspace, cx) {
            let _ = handle.update(cx, |view, window, cx| view.select(Some(selected), window, cx));
        }
    });
}

pub fn list_files(dir: &Path) -> Vec<String> {
    if let Some(files) = crate::git::files(dir) {
        return files;
    }
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "node_modules" || name == "target" {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(relative) = path.strip_prefix(dir) {
                files.push(relative.to_string_lossy().replace('\\', "/"));
            }
            if files.len() >= 20000 {
                return files;
            }
        }
    }
    files.sort();
    files
}

fn file_items(project: &Path, recent: &[String], files: &[String], local: bool, cx: &App) -> Vec<Item> {
    let theme = ui::theme(cx);
    let mut items = Vec::new();
    let rest = files.iter().filter(|file| !recent.contains(file));
    for (index, path) in recent.iter().chain(rest).enumerate() {
        let name = path.rsplit('/').next().unwrap_or(path);
        let (glyph, color) = icons::file(name);
        let target = project.to_path_buf();
        let relative = path.clone();
        let full = project.join(path);
        let opened = index < recent.len();
        let mut item = Item::new(path.clone(), move |view, window, cx| {
            crate::file_view::push_spot(view, cx);
            crate::file_view::open_file(view, &target, &relative, None, window, cx)
        })
        .glyph(glyph, Some(color.color(theme.dark)))
        .kind(Kind::File, format!("file:{}", full.display()))
        .rank(if opened { -30 - index as i32 } else { -50 });
        item.path = true;
        item.hidden_when_empty = !opened;
        if local {
            item.alternate = Some(std::rc::Rc::new(move |_, _, cx| cx.open_with_system(&full)));
        }
        items.push(item);
    }
    items
}

fn load_files(
    workspace: String,
    project: PathBuf,
    palette: gpui::Entity<Palette>,
    recent: Vec<String>,
    cx: &mut Context<WorkspaceView>,
) {
    let progress = store::begin_progress("listing files", cx);
    let listed =
        crate::backend::Backend::of(&workspace, &project, cx).ask::<Vec<String>>(crate::backend::Query::Files, cx);
    cx.spawn(async move |_, cx| {
        let files = listed.await.unwrap_or_default();
        cx.update(|cx| {
            store::finish_progress(progress, cx);
            let key = (workspace, project.clone());
            let cache = store::store(cx);
            if cache.read(cx).files.get(&key).is_some_and(|known| **known == files) {
                return;
            }
            let local = crate::uplink::remote_actions::owner(&key.0, &key.1, cx).is_none();
            let files = std::rc::Rc::new(files);
            cache.update(cx, |store, _| store.files.insert(key, files.clone()));
            palette.update(cx, |palette, cx| {
                let mut items: Vec<Item> =
                    palette.items.iter().filter(|item| item.kind != Some(Kind::File)).cloned().collect();
                items.extend(file_items(&project, &recent, &files, local, cx));
                palette.set_items(items, cx);
            });
        });
    })
    .detach();
}

pub fn command_palette(view: &mut WorkspaceView, commands: bool, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let mut items = everything(view, cx);
    let project = view
        .current_project_path(cx)
        .and_then(|path| view.state(cx)?.project(&path))
        .filter(|project| !project.is_scratch())
        .cloned();
    let workspace = view.workspace.clone();
    let target = view.current_project_path(cx).unwrap_or_default();
    let local = !crate::actions::away(view, &target, cx);
    if let Some(project) = &project {
        let cached = view.store(cx).files.get(&(workspace.clone(), project.path.clone())).cloned();
        let files = cached.as_deref().map_or(&[][..], Vec::as_slice);
        items.extend(file_items(&project.path, &project.recent_files, files, local, cx));
    }
    let placeholder = "search files, tabs, projects, commands…  > commands only";
    let palette = cx.new(|cx| Palette::new("palette", placeholder, items, 0, cx).everything(commands, cx));
    if !local {
        crate::uplink::remote_actions::refresh_palette(view, palette.clone(), target, cx);
    }
    if let Some(project) = project {
        load_files(workspace, project.path, palette.clone(), project.recent_files, cx);
    }
    view.show_palette(palette, window, cx);
}

pub fn everything(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> Vec<Item> {
    let theme = view.theme(cx);
    let store = view.store(cx);
    let mut items = Vec::new();
    for workspace in store.workspaces.iter().filter(|workspace| !workspace.closed) {
        for project in workspace.all_projects() {
            let words: Vec<String> =
                project.display_name().to_lowercase().split_whitespace().map(String::from).collect();
            for id in &project.tabs {
                let Some(session) = store.session(id) else { continue };
                let session = session.read(cx);
                let (workspace_id, tab) = (workspace.id.clone(), id.clone());
                let (glyph, color) = crate::sidebar::tab_glyph(session);
                items.push(
                    Item::new(session.display_title(), move |view, window, cx| {
                        select_anywhere(view, workspace_id.clone(), Selected::Tab(tab.clone()), window, cx)
                    })
                    .subtitle(format!("{} · {}", project.display_name(), paths::display(session.working_dir())))
                    .glyph(glyph, color.map(|color| color.color(theme.dark)))
                    .kind(Kind::Tab, format!("tab:{id}"))
                    .keywords(words.clone())
                    .place(mark::of_session(workspace, session, cx))
                    .rank(if workspace.id == view.workspace { 12 } else { 8 }),
                );
            }
        }
    }
    let mut others = crate::uplink::sidebar::palette_items(&theme, cx);
    others.retain(|other| items.iter().all(|item| item.key != other.key));
    items.extend(others);
    for workspace in store.workspaces.iter() {
        for project in &workspace.projects {
            let (workspace_id, path) = (workspace.id.clone(), project.path.clone());
            items.push(
                Item::new(project.display_name(), move |view, window, cx| {
                    select_anywhere(view, workspace_id.clone(), Selected::Project(path.clone()), window, cx)
                })
                .subtitle(paths::display(&project.path))
                .place(mark::of_project(workspace, project, cx))
                .glyph(icons::FOLDER, Some(project.color.map(|color| color.color(theme.dark)).unwrap_or(theme.accent)))
                .kind(Kind::Project, format!("project:{}", project.path.display()))
                .rank(10),
            );
        }
    }
    for workspace in store.workspaces.iter() {
        let id = workspace.id.clone();
        let subtitle = format!(
            "{} {}{}",
            workspace.projects.len(),
            if workspace.projects.len() == 1 { "project" } else { "projects" },
            if workspace.closed { ", closed" } else { "" }
        );
        items.push(
            Item::new(workspace.name.clone(), move |_, _, cx| {
                let id = id.clone();
                cx.defer(move |cx| {
                    crate::window::open(&id, cx);
                });
            })
            .subtitle(subtitle)
            .glyph(icons::WINDOW, None)
            .kind(Kind::Workspace, format!("workspace:{}", workspace.id))
            .rank(6),
        );
    }
    let target = view.current_project_path(cx).unwrap_or_default();
    if crate::actions::away(view, &target, cx) {
        items.extend(crate::uplink::remote_actions::palette_items(view, &target, cx));
        items.extend(commands(view, &theme, cx));
        items.extend(setting_items(view, &theme, cx));
        items.extend(reopen_items(view.store(cx)));
        return items;
    }
    for profile in settings::of(cx, &view.workspace).offered() {
        let (target, launcher) = (target.clone(), Launcher::Agent(profile.clone()));
        let command = crate::agents::command_name(&profile.executable);
        let (glyph, color) = profile.icon();
        items.push(
            Item::new(format!("New Tab: {}", profile.name), move |view, window, cx| {
                crate::actions::launch(view, &target, launcher.clone(), window, cx)
            })
            .subtitle(profile.summary())
            .glyph(glyph, Some(color.color(theme.dark)))
            .kind(Kind::Agent, format!("agent:{}", profile.id))
            .keywords([command.to_lowercase(), "agent".to_string()])
            .rank(4),
        );
    }
    for shell in settings::get(cx).shells.iter().filter(|shell| shell.is_launchable()) {
        let (target, launcher) = (target.clone(), Launcher::Shell(shell.clone()));
        items.push(
            Item::new(format!("New Shell: {}", shell.name), move |view, window, cx| {
                crate::actions::launch(view, &target, launcher.clone(), window, cx)
            })
            .subtitle(shell.path.clone())
            .glyph(icons::TERMINAL, None)
            .kind(Kind::Shell, format!("shell:{}", shell.path))
            .keywords(["terminal", "shell"])
            .rank(4),
        );
    }
    if let Some(list) = store.conversations_for(&target) {
        for conversation in list.iter().cloned() {
            let (target, title) = (target.clone(), conversation.title.clone());
            let name = crate::settings::get(cx).agent_name(&conversation.profile).to_string();
            let subtitle = format!("{name} · {}", crate::history::relative_age(conversation.modified));
            let (glyph, color) = icons::agent(conversation.kind.command());
            let key = format!("conversation:{}", conversation.id);
            let profile = name.to_lowercase();
            let launcher = Launcher::Resume(conversation);
            items.push(
                Item::new(title, move |view, window, cx| {
                    crate::actions::launch(view, &target, launcher.clone(), window, cx)
                })
                .subtitle(subtitle)
                .glyph(glyph, Some(color.color(theme.dark)))
                .kind(Kind::Conversation, key)
                .keywords([profile])
                .rank(2),
            );
        }
    }
    items.extend(commands(view, &theme, cx));
    items.extend(setting_items(view, &theme, cx));
    items.extend(reopen_items(store));
    items
}

fn setting_items(view: &WorkspaceView, theme: &crate::theme::Theme, cx: &App) -> Vec<Item> {
    let mut items = Vec::new();
    for setting in SETTINGS.iter().filter(|setting| {
        let custom = matches!(setting.control, Control::Custom);
        setting.shown && (!custom || matches!(setting.key, "theme_dark" | "theme_light" | "accent"))
    }) {
        let own = Some(view.workspace.clone())
            .filter(|id| setting.per_workspace() && settings::is_set(Some(id), &setting.path(), cx));
        let value = setting.value(setting.per_workspace().then_some(&view.workspace).map(String::as_str), cx);
        let switch = matches!(setting.control, Control::Switch);
        let scope = own.clone();
        let mut item = Item::new(setting.name, move |view, window, cx| {
            if switch {
                let on = setting.value(scope.as_deref(), cx).as_bool().unwrap_or_default();
                crate::settings_view::row::change(setting, scope.as_deref(), (!on).into(), window, cx);
            } else {
                crate::settings_view::show_setting(view, setting, scope.clone(), window, cx);
            }
        })
        .glyph(setting.page.glyph(), Some(theme.faint))
        .detail(match &own {
            Some(_) => format!("{} here", setting.show(&value, cx)),
            None => setting.show(&value, cx),
        })
        .kind(Kind::Setting, format!("setting:{}", setting.key))
        .id(setting.page.title())
        .keywords(setting.words.split_whitespace().map(String::from).chain([setting.choices(), setting.key.into()]))
        .rank(-4);
        item.hidden_when_empty = true;
        if switch {
            item.alternate = Some(std::rc::Rc::new(move |view, window, cx| {
                crate::settings_view::show_setting(view, setting, own.clone(), window, cx)
            }));
        }
        items.push(item);
    }
    items
}

fn commands(view: &WorkspaceView, theme: &crate::theme::Theme, cx: &App) -> Vec<Item> {
    let mut items = Vec::new();
    for command in COMMANDS.iter().filter(|command| !matches!(command.name, "command_palette" | "show_commands")) {
        if !cfg!(target_os = "macos") && matches!(command.name, "hide" | "hide_others" | "show_all") {
            continue;
        }
        let action = command.action;
        let mut item = Item::new(command.title, move |_, window, cx| window.dispatch_action(action(), cx))
            .id(command.name)
            .glyph(icons::COMMAND, Some(theme.faint))
            .kind(Kind::Command, format!("command:{}", command.name))
            .keywords(crate::commands::keywords(command))
            .detail(crate::commands::key_for(command.name, cx));
        item.off = crate::uplink::blocked::reason(view, command.name, cx).map(Into::into);
        item.rank = if item.off.is_some() { -40 } else { 0 };
        items.push(item);
    }
    items
}

fn reopen_items(store: &store::Store) -> Vec<Item> {
    let mut items = Vec::new();
    for workspace in store.workspaces.iter().filter(|workspace| workspace.closed) {
        let id = workspace.id.clone();
        items.push(
            Item::new(format!("Reopen Workspace: {}", workspace.name), move |_, _, cx| {
                let id = id.clone();
                cx.defer(move |cx| {
                    crate::window::open(&id, cx);
                });
            })
            .glyph(icons::WINDOW, None)
            .kind(Kind::Workspace, format!("workspace:{}", workspace.id))
            .keywords(["reopen", "restore"]),
        );
    }
    items
}

pub fn themes(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let workspace = view.workspace.clone();
    let settings = settings::of(cx, &workspace);
    let sides = [true, false].map(|dark| settings.theme_id(dark).to_string());
    let current = settings.theme_id(settings.is_dark(cx)).to_string();
    let themes = crate::theme::all(crate::theme::custom(cx));
    let pair = |id: &str| [true, false].map(|dark| crate::theme::side(id, dark).to_string()) == sides;
    let initial = themes.iter().position(|(id, _)| pair(id)).or(themes.iter().position(|(id, _)| *id == current));
    let items: Vec<Item> = themes
        .into_iter()
        .map(|(id, name)| {
            let (picked, previewed) = ((workspace.clone(), id.clone()), (workspace.clone(), id.clone()));
            let mut item = Item::new(name, move |_, _, cx| settings::pick_theme(&picked.0, &picked.1, cx))
                .glyph(icons::THEME, None)
                .detail(if crate::theme::is_automatic(&id) { "light + dark" } else { "" });
            item.preview = Some(std::rc::Rc::new(move |_, _, cx| {
                settings::preview_theme(&previewed.0, &previewed.1, cx);
            }));
            item
        })
        .collect();
    let initial = initial.unwrap_or(0);
    let palette = cx.new(|cx| Palette::new("theme", "select a theme", items, initial, cx));
    view.show_palette(palette, window, cx);
}

pub fn languages(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(editor) = crate::file_view::active_editor(view, cx) else { return };
    let editor = editor.read(cx);
    let chosen = editor.language;
    let detected = crate::highlight::language_name(&editor.full).unwrap_or(crate::highlight::PLAIN_TEXT);
    let theme = view.theme(cx);
    let (plain, plain_color) = icons::file("a.txt");
    let mut items = vec![
        Item::new("Auto Detect", |view, _, cx| crate::file_view::set_active_language(view, None, cx))
            .glyph(icons::AGENT, Some(theme.accent))
            .detail(detected),
        Item::new(crate::highlight::PLAIN_TEXT, |view, _, cx| {
            crate::file_view::set_active_language(view, Some(crate::highlight::PLAIN_TEXT), cx)
        })
        .glyph(plain, Some(plain_color.color(theme.dark))),
    ];
    for (name, sample) in crate::highlight::LANGUAGES {
        let (glyph, color) = icons::file(sample);
        items.push(
            Item::new(name, move |view, _, cx| crate::file_view::set_active_language(view, Some(name), cx))
                .glyph(glyph, Some(color.color(theme.dark))),
        );
    }
    let initial = match chosen {
        None => 0,
        Some(crate::highlight::PLAIN_TEXT) => 1,
        Some(name) => {
            crate::highlight::LANGUAGES.iter().position(|(known, _)| *known == name).map_or(0, |index| index + 2)
        }
    };
    let palette = cx.new(|cx| Palette::new("language", "select language", items, initial, cx));
    view.show_palette(palette, window, cx);
}

pub fn branches(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if crate::actions::away(view, &view.current_project_path(cx).unwrap_or_default(), cx) {
        crate::uplink::remote_actions::branches(view, window, cx);
        return;
    }
    let Some(dir) = view
        .selected_session(cx)
        .map(|session| session.read(cx).working_dir().to_path_buf())
        .or_else(|| view.current_project_path(cx))
    else {
        return;
    };
    let current = crate::git::current_branch(&dir);
    let list = crate::git::branches(&dir, 30);
    let mut items = Vec::new();
    for branch in list {
        let (target, name) = (dir.clone(), branch.clone());
        items.push(
            Item::new(branch.clone(), move |_, window, cx| {
                let (target, name) = (target.clone(), name.clone());
                run_git(format!("git switch {name}"), window, cx, move || crate::git::switch(&target, &name))
            })
            .glyph(icons::BRANCH, None)
            .detail(if Some(&branch) == current.as_ref() { "current" } else { "" }),
        );
    }
    let target = dir.clone();
    items.push(
        Item::new("New Branch…", move |view, window, cx| {
            let target = target.clone();
            crate::actions::prompt(view, "new branch", "", window, cx, move |name, _, window, cx| {
                if !name.is_empty() {
                    let target = target.clone();
                    run_git(format!("git switch -c {name}"), window, cx, move || {
                        crate::git::create_branch(&target, &name)
                    });
                }
            });
        })
        .glyph(icons::ADD, None),
    );
    let palette = cx.new(|cx| Palette::new("branch", "switch branch", items, 0, cx));
    view.show_palette(palette, window, cx);
}

fn run_git(
    text: String,
    window: &mut Window,
    cx: &mut App,
    action: impl FnOnce() -> Result<(), String> + Send + 'static,
) {
    let handle = window.window_handle();
    let progress = store::begin_progress(text, cx);
    cx.spawn(async move |cx| {
        let result = cx.background_executor().spawn(async move { action() }).await;
        cx.update(|cx| {
            store::finish_progress(progress, cx);
            if let Err(error) = result {
                let _ = handle.update(cx, |_, window, cx| {
                    drop(window.prompt(PromptLevel::Warning, "git failed", Some(&error), &["OK"], cx));
                });
            }
            store::store(cx).update(cx, |_, cx| cx.notify());
        });
    })
    .detach();
}

pub fn status_chips(view: &mut WorkspaceView, selected: usize, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    use crate::statusbar::Chip;
    let items = Chip::ALL
        .iter()
        .enumerate()
        .map(|(index, chip)| {
            let chip = *chip;
            Item::new(chip.title(), move |view, window, cx| {
                let asks = chip.asks(cx);
                chip.toggle(window, cx);
                if !asks {
                    status_chips(view, index, window, cx);
                }
            })
            .subtitle(chip.hint())
            .detail(icons::checkbox(chip.shown(cx)))
            .section(chip.group())
        })
        .collect();
    let palette = cx.new(|cx| Palette::new("status chips", "toggle a chip", items, selected, cx));
    view.show_palette(palette, window, cx);
}
