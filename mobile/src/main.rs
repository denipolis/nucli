mod agents;
mod alerts;
mod attach;
mod board;
mod bubbles;
mod chat;
mod chat_view;
mod chips;
mod code;
mod compose;
mod device;
mod devtools;
mod draft;
mod field;
mod field_text;
mod find;
mod folders;
mod haptic;
mod home;
mod kept;
mod link;
mod menus;
mod message_menu;
mod mirror;
mod native;
mod nearby;
mod network;
mod notes;
mod nucleus;
mod open;
mod page_view;
mod pages;
mod pair;
mod picker;
mod prefs;
mod project;
mod projects;
mod question;
mod question_files;
mod reactions;
mod refresh;
mod replies;
mod review;
mod runs;
mod scanner;
mod search;
mod settings;
mod sheet;
mod shell;
mod swipe;
mod terminal;
mod transfers;
mod ui;
mod usage;
mod viewer;
mod welcome;

use futures::StreamExt;
use gpui::{App, AppContext, WindowBounds, WindowOptions};

fn main() {
    let application = gpui_platform::application();
    let (opened, mut urls) = futures::channel::mpsc::unbounded::<Vec<String>>();
    application.on_open_urls(move |list| {
        let _ = opened.unbounded_send(list);
    });
    application.run(|cx: &mut App| {
        let mut presses = alerts::presses();
        if let Err(error) = cx.text_system().add_fonts(nucli_core::fonts::bundled()) {
            eprintln!("fonts: {error}");
        }
        let prefs = prefs::load();
        let link = link::start(prefs.name.clone(), cx);
        cx.set_global(prefs);
        let tested = std::env::var_os("NUCLI_CONTROL").is_some();
        let options = WindowOptions { window_bounds: bounds(cx), focus: !tested, ..Default::default() };
        let window = cx.open_window(options, |window, cx| {
            let home = cx.new(|cx| home::Home::new(link, window, cx));
            devtools::start(home.clone(), window, cx);
            home
        });
        match window {
            Ok(window) => {
                ui::dress(cx);
                cx.spawn(async move |cx| {
                    while let Some(press) = presses.next().await {
                        let _ = window.update(cx, |home, window, cx| home.pressed(press, window, cx));
                    }
                })
                .detach();
                cx.spawn(async move |cx| {
                    while let Some(list) = urls.next().await {
                        let _ = window.update(cx, |home, window, cx| {
                            if let Some(url) = list.first() {
                                home.open_url(url, window, cx);
                            }
                        });
                    }
                })
                .detach();
            }
            Err(error) => eprintln!("window: {error}"),
        }
        if !tested {
            cx.activate(true);
        }
    });
}

#[cfg(target_os = "ios")]
fn bounds(_: &App) -> Option<WindowBounds> {
    None
}

#[cfg(not(target_os = "ios"))]
fn bounds(cx: &App) -> Option<WindowBounds> {
    Some(WindowBounds::Windowed(gpui::Bounds::centered(None, gpui::size(gpui::px(390.0), gpui::px(844.0)), cx)))
}

mod viz_media;
