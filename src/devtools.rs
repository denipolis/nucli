use std::time::Duration;

use gpui::{App, InputEvent, Keystroke, Modifiers};

use crate::commands;

pub fn start(cx: &mut App) {
    let Some(path) = std::env::var_os("NUCLI_CONTROL") else { return };
    cx.spawn(async move |cx| {
        let mut done = 0;
        loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let lines: Vec<String> = text.lines().map(String::from).collect();
            for line in lines.iter().skip(done) {
                let line = line.clone();
                cx.update(|cx| run(&line, cx));
                cx.background_executor().timer(Duration::from_millis(60)).await;
            }
            done = lines.len().max(done);
        }
    })
    .detach();
}

fn uplink(line: &str, cx: &mut App) {
    let Some(entity) = crate::uplink::uplink(cx) else { return };
    let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
    let workspace = crate::store::store(cx).read(cx).windows.keys().next().cloned().unwrap_or_default();
    entity.update(cx, |uplink, cx| match command {
        "pair" => uplink.open_dialog(&workspace, true, cx),
        "join" => uplink.connect_to(rest, cx),
        "connect" => {
            if let Some(key) = uplink.nearby.iter().find(|nearby| nearby.name == rest).map(|nearby| nearby.key) {
                uplink.connect_nearby(key, cx);
            }
        }
        "allow" => uplink.allow(cx),
        "same" => uplink.confirm_same(cx),
        "deny" => uplink.deny(cx),
        "close" => uplink.close_dialog(cx),
        "access" => {
            let (level, name) = rest.split_once(' ').unwrap_or((rest, ""));
            let key = uplink.roster.devices.iter().find(|device| device.name == name);
            let access = match level {
                "control" => crate::uplink::devices::Access::Control,
                _ => crate::uplink::devices::Access::View,
            };
            if let Some(key) = key.and_then(|device| device.public()) {
                uplink.set_access(&key, access, cx);
            }
        }
        "role" => {
            let (role, name) = rest.split_once(' ').unwrap_or((rest, ""));
            let Ok(role) = serde_json::from_value::<crate::uplink::network::Role>(role.into()) else { return eprintln!("ROLE unknown") };
            let key = match name {
                "" => return uplink.choose(role, cx),
                "me" => uplink.me().to_string(),
                name => uplink.roster.devices.iter().find(|device| device.name == name).map(|device| device.key.clone()).unwrap_or_default(),
            };
            let set = uplink.set_role(&key, role, cx);
            eprintln!("ROLE {set:?}");
        }
        "remove" => {
            if let Some(key) = uplink.roster.devices.iter().find(|device| device.name == rest).and_then(|device| device.public()) {
                eprintln!("REMOVE {:?}", uplink.remove_member(&key, cx));
            }
        }
        "leave" => uplink.leave(cx),
        "again" => {
            uplink.open_dialog(&workspace, true, cx);
            if let Some((key, _)) = uplink.lost_computers().into_iter().find(|(_, name)| name == rest) {
                uplink.add_again(key, cx);
            }
        }
        "invite" => {
            uplink.plan_join(cx);
            uplink.join_planned(cx);
        }
        "plan" => uplink.plan_join(cx),
        "here" => {
            let (name, path) = rest.split_once(' ').unwrap_or((rest, ""));
            let Some(key) = uplink.roster.devices.iter().find(|device| device.name == name).and_then(|device| device.public()) else { return };
            let path = path.to_string();
            cx.defer(move |cx| {
                let Some(handle) = target(cx) else { return };
                let _ = handle.update(cx, |view, _, cx| crate::uplink::remote_actions::add_here(view, key, path, cx));
            });
        }
        "workspace" => {
            let hosts = |link: &crate::uplink::Link| {
                link.catalog.as_ref().is_some_and(|catalog| catalog.workspaces.iter().any(|item| item.name == rest))
            };
            if let Some(key) = uplink.links.iter().find(|(_, link)| hosts(link)).map(|(key, _)| *key) {
                crate::uplink::sidebar::open_workspace(key, rest.to_string(), cx);
            }
        }
        "ask" => {
            let request = match serde_json::from_str(rest) {
                Ok(request) => request,
                Err(error) => return eprintln!("ANSWER bad request: {error}"),
            };
            let Some(key) = uplink.links.keys().next().copied() else { return eprintln!("ANSWER offline") };
            let answer = uplink.ask(key, request);
            cx.background_executor()
                .spawn(async move {
                    let answer = answer.await.map(|answer| serde_json::to_string(&answer).unwrap_or_default());
                    eprintln!("ANSWER {}", answer.unwrap_or_else(|_| "none".into()));
                })
                .detach();
        }
        "open" => {
            let first = uplink.links.iter().find_map(|(key, link)| {
                let tab = link.catalog.as_ref()?.tabs.iter().find(|tab| rest.is_empty() || tab.title.contains(rest))?;
                Some((*key, tab.id.clone()))
            });
            if let Some((key, tab)) = first {
                uplink.open_mirror(key, &tab, &workspace, cx);
            }
        }
        _ => {
            let pairing = uplink.pairing().map(|(code, ..)| code).unwrap_or_default();
            let devices: Vec<String> = uplink.roster.devices.iter().map(|device| format!("{}:{:?}", device.name, device.access)).collect();
            let links: Vec<String> = uplink
                .links
                .values()
                .map(|link| format!("{}={}tabs", link.hello.name, link.catalog.as_ref().map_or(0, |catalog| catalog.tabs.len())))
                .collect();
            let network: Vec<String> =
                uplink.roster.network.iter().flat_map(|network| network.members()).map(|member| format!("{}:{:?}", member.name, member.role)).collect();
            eprintln!("NETWORK {:?} {network:?}", uplink.roster.network.as_ref().map(|network| network.id()[..8].to_string()));
            let nearby: Vec<String> = uplink.nearby.iter().map(|nearby| format!("{}{:?}", nearby.name, nearby.addresses)).collect();
            eprintln!(
                "UPLINK pairing={pairing} dialog={:?} note={:?} error={:?} devices={devices:?} links={links:?} nearby={nearby:?} mirrors={}",
                uplink.dialog.as_ref().map(|dialog| (dialog.step.label(), dialog.error.clone())),
                uplink.note,
                uplink.error,
                uplink.mirrors.len()
            );
        }
    });
}

static TARGET: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn target(cx: &App) -> Option<gpui::WindowHandle<crate::window::WorkspaceView>> {
    if !cx.has_global::<crate::store::StoreHandle>() {
        return None;
    }
    let store = crate::store::store(cx).read(cx);
    let wanted = TARGET.lock().ok().and_then(|target| target.clone());
    let chosen = wanted.and_then(|wanted| {
        store
            .every_workspace()
            .find(|workspace| workspace.title().contains(&wanted))
            .map(|workspace| workspace.id.clone())
    });
    match chosen {
        Some(id) => store.windows.get(&id).copied(),
        None => store.windows.values().next().copied(),
    }
}

fn run(line: &str, cx: &mut App) {
    let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
    if command == "quit" {
        crate::actions::request_quit(cx);
        return;
    }
    if command == "restart" {
        crate::actions::request_restart(cx);
        return;
    }
    if command == "window" {
        if let Ok(mut target) = TARGET.lock() {
            *target = Some(rest.trim().to_string()).filter(|text| !text.is_empty());
        }
        return;
    }
    if command == "edit" {
        if let Some(handle) = target(cx) {
            let relative = rest.trim().to_string();
            let _ = handle.update(cx, |view, window, cx| {
                let project = view.current_project_path(cx).unwrap_or_default();
                crate::file_view::open_file(view, &project, &relative, None, window, cx)
            });
        }
        return;
    }
    if command == "select" {
        if let Some(handle) = target(cx) {
            let title = rest.trim().to_string();
            let _ = handle.update(cx, |view, window, cx| {
                let found = view.state(cx).and_then(|state| {
                    state.ordered_tabs().into_iter().find(|id| {
                        view.store(cx)
                            .session(id)
                            .is_some_and(|session| session.read(cx).display_title().contains(&title))
                    })
                });
                if let Some(id) = found {
                    view.select_tab(&id, window, cx);
                }
            });
        }
        return;
    }
    if command == "file" {
        let handle = target(cx);
        if let Some(handle) = handle {
            let path = std::path::PathBuf::from(rest.trim());
            let _ = handle.update(cx, |view, window, cx| view.open_path(&path, None, window, cx));
        }
        return;
    }
    if command == "open" {
        let handle = crate::store::store(cx).read(cx).windows.values().next().copied();
        if let Some(handle) = handle {
            let path = std::path::PathBuf::from(rest.trim());
            let _ = handle.update(cx, |view, window, cx| crate::actions::open_folder(view, path, window, cx));
        }
        return;
    }
    if command == "uplink" {
        uplink(rest.trim(), cx);
        return;
    }
    if command == "attach" {
        let store = crate::store::store(cx).read(cx);
        let selected = store.workspaces.iter().find_map(|workspace| workspace.selected_tab().map(String::from));
        if let Some(session) = selected.and_then(|id| store.session(&id).cloned()) {
            crate::uplink::files::attach(session, vec![std::path::PathBuf::from(rest.trim())], cx);
        }
        return;
    }
    #[cfg(target_os = "macos")]
    if command == "event" {
        let event = rest.to_string();
        cx.spawn(async move |_| send_event(&event)).detach();
        return;
    }
    #[cfg(target_os = "macos")]
    if command == "menu" {
        let path = rest.trim().to_string();
        inspect_app(&path, false);
        cx.spawn(async move |_| inspect_app(&path, true)).detach();
        return;
    }
    let Some(window) = target(cx).map(gpui::AnyWindowHandle::from).or_else(|| cx.windows().first().copied()) else {
        return;
    };
    let _ = window.update(cx, |_, window, cx| match command {
        "keys" => {
            for key in rest.split_whitespace() {
                if let Ok(keystroke) = Keystroke::parse_with_os(key, cx.platform_info().os) {
                    window.dispatch_keystroke(keystroke, cx);
                }
            }
        }
        "type" => {
            for character in rest.chars() {
                let key = character.to_string();
                let keystroke = Keystroke { modifiers: Modifiers::default(), key: key.clone(), key_char: Some(key) };
                window.dispatch_keystroke(keystroke, cx);
            }
        }
        "dump" => {
            let state = crate::store::store(cx).read(cx).snapshot(false, cx);
            eprintln!("DUMP {}", serde_json::to_string(&state).unwrap_or_default());
            let store = crate::store::store(cx);
            for review in &store.read(cx).reviews {
                let files: Vec<String> = review
                    .files
                    .iter()
                    .flatten()
                    .map(|change| format!("{}{}+{}-{}", change.status, change.path, change.added, change.removed))
                    .collect();
                eprintln!("REVIEW {} files={files:?}", review.id);
            }
            for (id, session) in store.read(cx).sessions.iter() {
                let session = session.read(cx);
                eprintln!(
                    "SESSION {id} kind={:?} title={} fg={:?} activity={:?} retry={:?} attention={} exit={:?} grid={}x{}",
                    session.kind,
                    session.display_title(),
                    session.foreground,
                    session.activity,
                    session.retrying(),
                    session.attention,
                    session.exit,
                    session.terminal.size().cols,
                    session.terminal.size().rows
                );
            }
        }
        "text" => {
            let store = crate::store::store(cx);
            if let Some(session) = store.read(cx).sessions.get(rest.trim()) {
                eprintln!("TEXT {}", session.read(cx).terminal.text(40));
            }
        }
        "chat" => {
            let store = crate::store::store(cx);
            let found = store.read(cx).sessions.iter().find(|(id, _)| id.starts_with(rest.trim())).map(|(_, s)| s);
            if let Some(session) = found.map(|session| session.read(cx)) {
                for message in session.chat.messages.iter() {
                    let result =
                        message.call.as_ref().map(|call| (&call.result, call.failed, call.added, call.removed));
                    eprintln!("MESSAGE {:?} {:?} {result:?} {:?}", message.role, message.text, message.task);
                }
                let sent: Vec<_> =
                    session.chat.outgoing.iter().map(|sent| (&sent.text, sent.pending_label())).collect();
                let lines = session.terminal.screen_lines();
                let asked = session.asked(&lines).map(|(top, last)| &lines[top..=last]);
                eprintln!(
                    "CHAT mode={:?} background={} shown={} sent={sent:?}",
                    session.chat.mode, session.background, session.chat.shown
                );
                if let Some(agent) = &session.chat.agent {
                    eprintln!("AGENT {} {} messages={}", agent.id, agent.label, agent.messages().len());
                }
                eprintln!("DRAFT {:?}", session.chat.draft);
                eprintln!("TASKS {:?} {:?}", session.chat.tasks.footer, session.chat.background());
                eprintln!("ASKED {asked:?}");
            }
        }
        "send" => {
            let (prefix, text) = rest.split_once(' ').unwrap_or((rest, ""));
            let store = crate::store::store(cx);
            let found = store.read(cx).sessions.iter().find(|(id, _)| id.starts_with(prefix)).map(|(_, s)| s.clone());
            if let Some(session) = found {
                session.update(cx, |session, cx| session.type_message(text, cx));
            }
        }
        "screen" => {
            let store = crate::store::store(cx);
            if let Some(session) = store.read(cx).sessions.get(rest.trim()) {
                eprintln!("SCREEN {}", session.read(cx).terminal.screen_lines().join("|"));
            }
        }
        "resize" => {
            let mut parts = rest.split_whitespace().filter_map(|part| part.parse::<f32>().ok());
            if let (Some(width), Some(height)) = (parts.next(), parts.next()) {
                window.resize(gpui::size(gpui::px(width), gpui::px(height)));
            }
        }
        "notification_click" => crate::notify::clicked(rest.trim().to_string()),
        "draw" => window.draw(cx).clear(cx),
        "activate" => {
            cx.activate(true);
            window.activate_window();
        }
        "capture" => {
            let mut parts = rest.split_whitespace();
            if let (Some(id), Some(path)) = (parts.next().and_then(|id| id.parse().ok()), parts.next()) {
                capture(id, path);
            }
        }
        "drop" => {
            let mut parts = rest.splitn(3, ' ');
            let (Some(x), Some(y), Some(path)) = (parts.next(), parts.next(), parts.next()) else { return };
            let (Ok(x), Ok(y)) = (x.parse::<f32>(), y.parse::<f32>()) else { return };
            let position = gpui::point(gpui::px(x), gpui::px(y));
            let paths = gpui::ExternalPaths(vec![std::path::PathBuf::from(path.trim())].into());
            window.dispatch_event(gpui::FileDropEvent::Entered { position, paths }.to_platform_input(), cx);
            window.defer(cx, move |window, cx| {
                window.dispatch_event(gpui::FileDropEvent::Submit { position }.to_platform_input(), cx);
            });
        }
        "hover" => {
            let mut parts = rest.split_whitespace().filter_map(|part| part.parse::<f32>().ok());
            let (Some(x), Some(y)) = (parts.next(), parts.next()) else { return };
            let event = gpui::MouseMoveEvent {
                position: gpui::point(gpui::px(x), gpui::px(y)),
                pressed_button: None,
                modifiers: Modifiers::default(),
            };
            window.dispatch_event(event.to_platform_input(), cx);
        }
        "click" => {
            let mut parts = rest.split_whitespace();
            let numbers: Vec<f32> = parts.by_ref().take(2).filter_map(|part| part.parse().ok()).collect();
            let [x, y] = numbers[..] else { return };
            let kind = parts.next().unwrap_or("left");
            let position = gpui::point(gpui::px(x), gpui::px(y));
            let button = match kind {
                "right" => gpui::MouseButton::Right,
                "middle" => gpui::MouseButton::Middle,
                _ => gpui::MouseButton::Left,
            };
            let modifiers = match kind {
                "cmd" => Modifiers { platform: true, ..Default::default() },
                _ => Modifiers::default(),
            };
            let clicks = if kind == "double" { 2 } else { 1 };
            let moved = gpui::MouseMoveEvent { position, pressed_button: None, modifiers };
            window.dispatch_event(moved.to_platform_input(), cx);
            for click_count in 1..=clicks {
                let down = gpui::MouseDownEvent { button, position, modifiers, click_count, first_mouse: false };
                window.dispatch_event(down.to_platform_input(), cx);
                let up = gpui::MouseUpEvent { button, position, modifiers, click_count };
                window.dispatch_event(up.to_platform_input(), cx);
            }
        }
        "scroll" => {
            let mut parts = rest.split_whitespace().filter_map(|part| part.parse::<f32>().ok());
            let (Some(x), Some(y), Some(dy)) = (parts.next(), parts.next(), parts.next()) else { return };
            let dx = parts.next().unwrap_or(0.0);
            let event = gpui::ScrollEvent {
                position: gpui::point(gpui::px(x), gpui::px(y)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(dx), gpui::px(dy))),
                ..Default::default()
            };
            window.dispatch_event(event.to_platform_input(), cx);
        }
        "action" => {
            if let Some(command) = commands::find(rest.trim()) {
                window.dispatch_action((command.action)(), cx);
            }
        }
        _ => {}
    });
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
fn send_event(line: &str) {
    use core_graphics::geometry::{CGPoint, CGRect};
    use objc::runtime::{BOOL, NO, Object};
    use objc::{class, msg_send, sel, sel_impl};
    let parts: Vec<&str> = line.split_whitespace().collect();
    let [number, kind, rest @ ..] = parts.as_slice() else { return };
    let Ok(number) = number.parse::<isize>() else { return };
    let time: f64 = 0.0;
    let null: *mut Object = std::ptr::null_mut();
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let window: *mut Object = msg_send![app, windowWithWindowNumber: number];
        if window.is_null() {
            return;
        }
        if *kind == "front" {
            let _: () = msg_send![window, orderFrontRegardless];
            let _: () = msg_send![window, makeKeyWindow];
            return;
        }
        if *kind == "close" {
            let _: () = msg_send![window, performClose: null];
            return;
        }
        if *kind == "paint" {
            let content: *mut Object = msg_send![window, contentView];
            let subviews: *mut Object = msg_send![content, subviews];
            let count: usize = msg_send![subviews, count];
            let views = std::iter::once(content)
                .chain((0..count).map(|index| -> *mut Object { msg_send![subviews, objectAtIndex: index] }));
            for view in views {
                let answers: BOOL = msg_send![view, respondsToSelector: sel!(displayLayer:)];
                if answers != NO {
                    let layer: *mut Object = msg_send![view, layer];
                    let _: () = msg_send![view, displayLayer: layer];
                    break;
                }
            }
            return;
        }
        if *kind == "key" {
            let [text, code, flags] = rest else { return };
            let text = match *text {
                "esc" => "\u{1b}",
                "ret" => "\r",
                "space" => " ",
                other => other,
            };
            let Ok(text) = std::ffi::CString::new(text) else { return };
            let chars: *mut Object = msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()];
            let event: *mut Object = msg_send![class!(NSEvent),
                keyEventWithType: 10usize
                location: CGPoint::new(0.0, 0.0)
                modifierFlags: flags.parse::<usize>().unwrap_or(0)
                timestamp: time
                windowNumber: number
                context: null
                characters: chars
                charactersIgnoringModifiers: chars
                isARepeat: NO
                keyCode: code.parse::<u16>().unwrap_or(0)];
            let handled: BOOL = msg_send![window, performKeyEquivalent: event];
            let menu: *mut Object = msg_send![app, mainMenu];
            let claimed: BOOL = if handled == NO { msg_send![menu, performKeyEquivalent: event] } else { handled };
            eprintln!("EVENT window={} menu={}", handled != NO, claimed != NO && handled == NO);
            if claimed == NO {
                let _: () = msg_send![window, sendEvent: event];
            }
            return;
        }
        let content: *mut Object = msg_send![window, contentView];
        if *kind == "text" || *kind == "mark" {
            #[repr(C)]
            struct Range(usize, usize);
            let Ok(text) = std::ffi::CString::new(rest.join(" ")) else { return };
            let chars: *mut Object = msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()];
            let none = || Range(isize::MAX as usize, 0);
            let responder: *mut Object = msg_send![window, firstResponder];
            if *kind == "text" {
                let _: () = msg_send![responder, insertText: chars replacementRange: none()];
            } else {
                let _: () =
                    msg_send![responder, setMarkedText: chars selectedRange: Range(0, 0) replacementRange: none()];
            }
            return;
        }
        let (x, y, flags) = match rest {
            [x, y] => (x, y, "0"),
            [x, y, flags] => (x, y, *flags),
            _ => return,
        };
        let (Ok(x), Ok(y)) = (x.parse::<f64>(), y.parse::<f64>()) else { return };
        let frame: CGRect = msg_send![content, frame];
        let code: usize = match *kind {
            "down" => 1,
            "up" => 2,
            "rdown" => 3,
            "rup" => 4,
            "move" => 5,
            _ => 6,
        };
        let event: *mut Object = msg_send![class!(NSEvent),
            mouseEventWithType: code
            location: CGPoint::new(x, frame.size.height - y)
            modifierFlags: flags.parse::<usize>().unwrap_or(0)
            timestamp: time
            windowNumber: number
            context: null
            eventNumber: 0isize
            clickCount: 1isize
            pressure: 1.0f32];
        let event: *mut Object = if code == 3 || code == 4 {
            #[link(name = "CoreGraphics", kind = "framework")]
            unsafe extern "C" {
                fn CGEventSetIntegerValueField(event: *mut std::ffi::c_void, field: u32, value: i64);
            }
            let native: *mut std::ffi::c_void = msg_send![event, CGEvent];
            CGEventSetIntegerValueField(native, 3, 1);
            msg_send![class!(NSEvent), eventWithCGEvent: native]
        } else {
            event
        };
        let _: () = msg_send![window, sendEvent: event];
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
fn inspect_app(path: &str, perform: bool) {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    unsafe fn text(value: *mut Object) -> String {
        if value.is_null() {
            return String::new();
        }
        let bytes: *const std::ffi::c_char = unsafe { msg_send![value, UTF8String] };
        unsafe { std::ffi::CStr::from_ptr(bytes) }.to_string_lossy().into_owned()
    }
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let main: *mut Object = msg_send![app, mainMenu];
        let tops: isize = msg_send![main, numberOfItems];
        for top in 0..tops {
            let item: *mut Object = msg_send![main, itemAtIndex: top];
            let menu: *mut Object = msg_send![item, submenu];
            let name = text(msg_send![item, title]);
            if menu.is_null() {
                continue;
            }
            let rows: isize = msg_send![menu, numberOfItems];
            for row in 0..rows {
                let item: *mut Object = msg_send![menu, itemAtIndex: row];
                let title = text(msg_send![item, title]);
                let full = format!("{name}/{title}");
                if perform {
                    if full == path {
                        let _: () = msg_send![menu, performActionForItemAtIndex: row];
                    }
                } else if !title.is_empty() {
                    let key = text(msg_send![item, keyEquivalent]);
                    let mask: usize = msg_send![item, keyEquivalentModifierMask];
                    eprintln!("MENU {full} key={key:?} mask={mask:#x}");
                }
            }
        }
        if !perform {
            let tile: *mut Object = msg_send![app, dockTile];
            eprintln!("BADGE {:?}", text(msg_send![tile, badgeLabel]));
        }
    }
}

#[cfg(target_os = "macos")]
fn capture(id: u32, path: &str) {
    use core_graphics::geometry::{CGPoint, CGRect, CGSize};
    use core_graphics::window::{create_image, kCGWindowImageBoundsIgnoreFraming, kCGWindowListOptionIncludingWindow};
    let Some(image) = create_image(
        CGRect::new(&CGPoint::new(f64::INFINITY, f64::INFINITY), &CGSize::new(0.0, 0.0)),
        kCGWindowListOptionIncludingWindow,
        id,
        kCGWindowImageBoundsIgnoreFraming,
    ) else {
        eprintln!("capture failed");
        return;
    };
    let (width, height, stride) = (image.width(), image.height(), image.bytes_per_row());
    let data = image.data();
    let bytes = data.bytes();
    let mut pixels = Vec::with_capacity(width * height * 4);
    for row in 0..height {
        for column in 0..width {
            let offset = row * stride + column * 4;
            pixels.extend_from_slice(&[bytes[offset + 2], bytes[offset + 1], bytes[offset], 255]);
        }
    }
    if let Some(buffer) = image::RgbaImage::from_raw(width as u32, height as u32, pixels) {
        let _ = buffer.save(path);
    }
}

#[cfg(not(target_os = "macos"))]
fn capture(_id: u32, _path: &str) {}
