mod actions;
mod acts;
mod agent_info;
mod agent_kind;
mod agent_list;
mod agents;
mod answer;
mod antigravity;
mod awake;
mod backend;
mod board_view;
mod cache;
mod changes;
mod chat;
mod chat_agent;
mod chat_complete;
mod chat_preview;
mod chat_tasks;
mod chat_text;
mod claude;
mod cli;
mod commands;
mod commits;
mod control;
#[cfg(debug_assertions)]
mod devtools;
mod docks;
mod docks_view;
mod drag_out;
mod editor;
mod failure;
mod file_ops;
mod file_view;
mod files;
mod find;
mod font_picker;
mod fuzzy;
mod git;
mod handover;
mod heartbeat;
mod highlight;
mod history;
mod hold;
mod hover_card;
mod idea_fork;
mod idea_view;
mod ideas;
mod image_view;
#[cfg(target_os = "macos")]
mod import;
mod instance;
mod kept;
mod limit;
mod markup;
#[cfg(test)]
mod measured;
mod memory_view;
mod menu;
mod messages;
mod models;
mod modes;
mod motion;
mod navigate;
mod note_text;
pub mod note_ui;
mod notices;
mod notify;
mod nucleus;
mod nucleus_actions;
mod nucleus_menu;
mod nucleus_tabs;
mod nucleus_view;
mod onboarding;
mod overview;
mod pack;
mod palette;
mod palettes;
mod panel;
mod panic_log;
mod path_links;
mod paths;
mod persist;
mod pi;
mod picks;
mod posts;
mod process;
mod programs;
mod prompt;
mod reactions;
mod resize;
mod resume;
mod review;
mod screen_model;
mod search;
mod search_view;
mod session;
mod settings;
mod settings_list;
mod settings_view;
mod sidebar;
use nucli_core::spinner;
mod splits;
mod splits_view;
mod standby;
mod status;
mod statusbar;
mod store;
mod subagents;
use nucli_core::strip;
mod switcher;
mod terminal;
mod text_input;
mod theme;
mod titlebar;
mod transcript;
mod typing;
mod ui;
mod update;
mod uplink;
mod usage;
mod usage_board;
mod usage_view;
mod video;
mod video_view;
mod watcher;
mod window;
mod worktree;

use nucli_core::icons;

use gpui::{App, Application};

use crate::commands::Quit;

fn start_application() -> Application {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let started = std::panic::catch_unwind(gpui_platform::application);
    std::panic::set_hook(hook);
    started.unwrap_or_else(|panic| {
        let reason = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("unknown error");
        let reason = reason.rsplit("value: ").next().unwrap_or(reason);
        let text = format!("Nucli could not start. Check your graphics drivers.\n\n{reason}");
        eprintln!("{text}");
        notify::alert(&text);
        std::process::exit(1);
    })
}

fn load_fonts(cx: &mut App) {
    if let Err(error) = cx.text_system().add_fonts(nucli_core::fonts::bundled()) {
        eprintln!("fonts: {error}");
    }
}

fn watch_config(cx: &mut App) {
    cx.spawn(async move |cx| {
        let modified = |path: std::path::PathBuf| std::fs::metadata(path).and_then(|meta| meta.modified()).ok();
        let mut settings_time = modified(paths::settings_file());
        let mut keys_time = modified(paths::keybindings_file());
        let stamp = || {
            let entries = std::fs::read_dir(paths::themes_dir()).ok()?;
            let mut files: Vec<_> = entries
                .flatten()
                .filter_map(|entry| Some((entry.file_name(), entry.metadata().ok()?.modified().ok()?)))
                .collect();
            files.sort();
            Some(files)
        };
        let mut themes_stamp = stamp();
        loop {
            cx.background_executor().timer(std::time::Duration::from_millis(700)).await;
            let settings_now = modified(paths::settings_file());
            let keys_now = modified(paths::keybindings_file());
            if settings_now != settings_time {
                settings_time = settings_now;
                cx.update(settings::reload);
            }
            let themes_now = stamp();
            if themes_now != themes_stamp {
                themes_stamp = themes_now;
                cx.update(theme::reload);
            }
            if keys_now != keys_time {
                keys_time = keys_now;
                cx.update(apply_keys);
            }
        }
    })
    .detach();
}

#[cfg(unix)]
fn quit_on_terminate(cx: &mut App) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static TERMINATING: AtomicBool = AtomicBool::new(false);
    extern "C" fn terminating(_: libc::c_int) {
        TERMINATING.store(true, Ordering::Relaxed);
        instance::LEAVING.store(true, Ordering::SeqCst);
    }
    unsafe {
        libc::signal(libc::SIGTERM, terminating as *const () as libc::sighandler_t);
    }
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
            if TERMINATING.load(Ordering::Relaxed) {
                cx.update(instance::quit);
                break;
            }
        }
    })
    .detach();
}

#[cfg(not(unix))]
fn quit_on_terminate(_: &mut App) {}

fn apply_keys(cx: &mut App) {
    let mut bindings = text_input::bindings();
    bindings.extend(editor::bindings());
    bindings.extend(chat::bindings());
    commands::apply(cx, bindings);
}

fn folder_from_url(url: &str) -> Option<std::path::PathBuf> {
    let path = url.strip_prefix("file://")?;
    let mut decoded = Vec::with_capacity(path.len());
    let bytes = path.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let escape = (bytes[index] == b'%')
            .then(|| bytes.get(index + 1..index + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        match escape {
            Some(byte) => {
                decoded.push(byte);
                index += 3;
            }
            None => {
                decoded.push(bytes[index]);
                index += 1;
            }
        }
    }
    Some(std::path::PathBuf::from(String::from_utf8_lossy(&decoded).into_owned()))
}

fn open_folders(folders: Vec<std::path::PathBuf>, cx: &mut App) {
    if !cx.has_global::<store::StoreHandle>() {
        return;
    }
    let store = store::store(cx);
    let target = store
        .read(cx)
        .last_workspace
        .clone()
        .filter(|id| store.read(cx).windows.contains_key(id))
        .or_else(|| store.read(cx).windows.keys().next().cloned());
    let Some(handle) = target.and_then(|id| window::open(&id, cx)) else { return };
    let _ = handle.update(cx, |view, window, cx| {
        window.activate_window();
        for folder in folders.into_iter().filter(|folder| folder.is_dir()) {
            actions::open_folder(view, folder, window, cx);
        }
    });
}

fn folder_arguments() -> Vec<std::path::PathBuf> {
    std::env::args_os()
        .skip(1)
        .map(std::path::PathBuf::from)
        .filter_map(|path| std::fs::canonicalize(path).ok())
        .collect()
}

pub fn launch(cx: &mut App) {
    control::start(cx);
    let store = store::init(cx);
    store.update(cx, |store, cx| {
        store.start_polling(cx);
        store.start_watching(cx);
    });
    uplink::init(cx);
    kept::sweep(cx);
    crate::awake::restore(cx);
    cx.on_app_quit(|cx| {
        let windows: Vec<_> = store::store(cx).read(cx).windows.values().copied().collect();
        for window in windows {
            let _ = window.update(cx, |view, _, cx| {
                settings_view::commit_all(view, cx);
                file_view::autosave_all(view, cx);
            });
        }
        let state = store::store(cx).read(cx).snapshot(true, cx);
        state.write();
        let sessions: Vec<_> = store::store(cx).read(cx).sessions.values().cloned().collect();
        for session in sessions {
            session.update(cx, |session, _| session.kill());
        }
        worktree::wait_for_cleanup();
        async {}
    })
    .detach();
    let mut open: Vec<String> = store
        .read(cx)
        .workspaces
        .iter()
        .filter(|workspace| !workspace.closed)
        .map(|workspace| workspace.id.clone())
        .collect();
    if open.is_empty() {
        let last = store.read(cx).last_workspace.clone();
        let fallback = store.read(cx).workspaces.first().map(|workspace| workspace.id.clone());
        open.extend(last.or(fallback));
    }
    open.extend(store.read(cx).remotes.iter().filter(|remote| !remote.closed).map(|remote| remote.id.clone()));
    let last = store.read(cx).last_workspace.clone();
    open.sort_by_key(|id| Some(id) == last.as_ref());
    for id in open {
        window::open(&id, cx);
    }
    watch_config(cx);
    let arguments = folder_arguments();
    if !arguments.is_empty() {
        open_folders(arguments, cx);
    }
}

#[cfg(windows)]
#[unsafe(no_mangle)]
pub extern "C" fn nucli_main() {
    run();
}

fn clear_remote_cache(cx: &App) {
    let folder = paths::cache_dir().join("remote");
    let old: Vec<_> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    cx.background_executor()
        .spawn(async move {
            for path in old {
                let _ = std::fs::remove_dir_all(path);
            }
        })
        .detach();
}

pub fn run() {
    if let cli::Launch::Command(args) = cli::launch() {
        std::process::exit(cli::run(args));
    }
    panic_log::install();
    match instance::acquire(&folder_arguments()) {
        Ok(true) => {}
        Ok(false) => std::process::exit(0),
        Err(error) => {
            eprintln!("nucli: {error}");
            std::process::exit(1);
        }
    }
    update::apply_staged();
    let application = start_application();
    let (opened, mut opened_events) = futures::channel::mpsc::unbounded::<Vec<std::path::PathBuf>>();
    application.on_open_urls(move |urls| {
        let _ = opened.unbounded_send(urls.iter().filter_map(|url| folder_from_url(url)).collect());
    });
    application.run(|cx: &mut App| {
        load_fonts(cx);
        let onboarding = settings::load(cx);
        update::init(cx);
        theme::reload(cx);
        ui::init(cx);
        motion::init(cx);
        cx.set_prompt_builder(prompt::build);
        apply_keys(cx);
        if cfg!(target_os = "macos") {
            cx.set_menus(commands::menus());
        }
        cx.on_action(|_: &Quit, cx| cx.defer(actions::request_quit));
        quit_on_terminate(cx);
        clear_remote_cache(cx);
        cx.spawn(async move |cx| {
            use futures::StreamExt;
            while let Some(folders) = opened_events.next().await {
                cx.update(|cx| open_folders(folders, cx));
            }
        })
        .detach();
        #[cfg(debug_assertions)]
        devtools::start(cx);
        cx.on_app_quit(|_| {
            instance::LEAVING.store(true, std::sync::atomic::Ordering::SeqCst);
            async {}
        })
        .detach();
        if onboarding {
            control::start(cx);
            onboarding::open(cx);
        } else {
            launch(cx);
        }
        if std::env::var_os("NUCLI_CONTROL").is_none() {
            cx.activate(true);
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_folder_urls() {
        assert_eq!(super::folder_from_url("file:///a%20b/c").unwrap(), std::path::PathBuf::from("/a b/c"));
        assert!(super::folder_from_url("https://x").is_none());
    }
}
