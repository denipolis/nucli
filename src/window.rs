use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, Point, Render, Styled, Subscription, TitlebarOptions, Window, WindowBounds,
    WindowHandle, WindowOptions, deferred, div, point, px, size,
};

use crate::menu::{self, Menu};
use crate::motion::{self, Fade, Kept};
use crate::palette::{Palette, PaletteEvent};
use crate::persist::{Selected, View};
use crate::session::Session;
use crate::settings::{self, FONT, StartMode};
use crate::store::{self, Store, Workspace};
use crate::text_input::{InputEvent, TextInput};
use crate::ui;

pub enum Rename {
    Project(PathBuf),
    Tab(String),
}

pub struct WorkspaceView {
    pub workspace: String,
    pub focus: FocusHandle,
    pub filters: HashMap<View, Entity<TextInput>>,
    pub rename: Option<(Rename, Entity<TextInput>)>,
    pub menu: Option<Rc<Menu>>,
    menu_kept: Kept<Rc<Menu>>,
    pub palette: Option<Entity<Palette>>,
    palette_kept: Kept<Entity<Palette>>,
    pub prompt_left: Option<Entity<crate::prompt::Prompt>>,
    pub review_dialog: Option<crate::review::Dialog>,
    pub pointed: Option<String>,
    pub press: Option<(crate::hold::Launch, std::time::Instant)>,
    pub title_menu: Option<usize>,
    pub title_menu_bounds: std::rc::Rc<std::cell::RefCell<Vec<gpui::Bounds<gpui::Pixels>>>>,
    pub status_open: bool,
    pub status_fade: Fade,
    pub usage_open: bool,
    pub usage_fade: Fade,
    pub prompt_text: String,
    pub switcher: Option<crate::switcher::Switcher>,
    pub panel: crate::panel::PanelState,
    pub files: crate::file_view::Files,
    pub resizing: Option<crate::resize::Resizing>,
    pub view_drag: bool,
    pub dock_bounds: crate::docks_view::PanelBounds,
    pub pane_bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    pub moving_note: Option<(String, gpui::Point<Pixels>)>,
    pub drop_target: Option<crate::splits_view::DropTarget>,
    pub drop_area: Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub dragging_titlebar: bool,
    pub shown_tab: Option<String>,
    pub settings: Option<crate::settings_view::SettingsPage>,
    pub settings_left: Option<crate::settings_view::SettingsPage>,
    pub settings_fade: Fade,
    pub memory: crate::memory_view::State,
    pub markup: Option<Entity<crate::markup::view::MarkupView>>,
    pub markup_kept: Kept<Entity<crate::markup::view::MarkupView>>,
    pub markup_drafts: Vec<crate::markup::view::Draft>,
    pub pairing_fade: Fade,
    pub nucleus_strip: gpui::ScrollHandle,
    pub board: crate::board_view::Board,
    pub idea_details: std::collections::HashSet<String>,
    pub path_checks: RefCell<crate::path_links::Checks>,
    pub flash: crate::nucleus_view::Flash,
    _subscriptions: Vec<Subscription>,
}

pub fn open(workspace: &str, cx: &mut App) -> Option<WindowHandle<WorkspaceView>> {
    let store = store::store(cx);
    if let Some(handle) = store.read(cx).windows.get(workspace).copied() {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
        return Some(handle);
    }
    let state = store.read(cx).workspace(workspace)?.clone();
    let reopen = state.closed;
    let mode = settings::of(cx, workspace).start_mode;
    store.update(cx, |store, cx| {
        if let Some(target) = store.workspace_mut(workspace) {
            target.closed = false;
            match mode {
                StartMode::Last => {}
                _ if target.host.is_some() => {}
                mode => target.nucleus.shown = mode == StartMode::Nucleus,
            }
        }
        store.restore(workspace, cx);
    });
    let bounds =
        state.window.bounds.map(|[x, y, w, h]| Bounds::new(point(px(x), px(y)), size(px(w), px(h)))).unwrap_or_else(
            || {
                let cascade = px(28.0) * cx.windows().len() as f32;
                let mut bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
                bounds.origin += point(cascade, cascade);
                bounds
            },
        );
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(state.title().into()),
            appears_transparent: cfg!(any(target_os = "macos", windows)),
            traffic_light_position: Some(point(px(10.0), px(9.0))),
        }),
        app_id: Some("uk.polishch.nucli".into()),
        window_decorations: Some(gpui::WindowDecorations::Server),
        window_min_size: Some(size(px(480.0), px(320.0))),
        ..Default::default()
    };
    let id = workspace.to_string();
    let opened = cx.open_window(options, |window, cx| cx.new(|cx| WorkspaceView::new(id, window, cx)));
    let handle = match opened {
        Ok(handle) => handle,
        Err(error) => {
            let text = format!("Nucli could not open a window: {error:#}");
            eprintln!("{text}");
            crate::notify::alert(&text);
            if cx.windows().is_empty() {
                crate::instance::quit(cx);
            }
            return None;
        }
    };
    store.update(cx, |store, cx| {
        store.windows.insert(workspace.to_string(), handle);
        store.last_workspace = Some(workspace.to_string());
        if reopen {
            store.changed(cx);
        }
    });
    let _ = handle.update(cx, |view, window, cx| {
        view.focus_current(window, cx);
        crate::nucleus::ensure(view, window, cx);
    });
    store.update(cx, |store, cx| {
        if store.ui.docks.shown(View::History) && store.history.is_none() {
            store.refresh_history(cx);
        }
    });
    Some(handle)
}

impl WorkspaceView {
    pub fn new(workspace: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        ui::watch_appearance(window, cx);
        settings::assign_window(window, &workspace);
        let store = store::store(cx);
        let filters: HashMap<View, Entity<TextInput>> = View::ALL
            .into_iter()
            .filter(|kind| kind.list())
            .map(|kind| (kind, cx.new(|cx| TextInput::new("filter", cx))))
            .collect();
        let mut subscriptions: Vec<Subscription> = filters
            .iter()
            .map(|(kind, filter)| {
                let kind = *kind;
                cx.subscribe_in(filter, window, move |view, filter, event, window, cx| match event {
                    InputEvent::Cancel => {
                        filter.update(cx, |input, cx| input.clear(cx));
                        view.focus_current(window, cx);
                    }
                    InputEvent::Submit => view.select_first_match(kind, window, cx),
                    _ => cx.notify(),
                })
            })
            .collect();
        let search = cx.new(|cx| TextInput::new("Search tasks", cx));
        subscriptions.push(cx.subscribe_in(&search, window, |view, _, event, window, cx| {
            crate::board_view::filter_event(view, event, window, cx)
        }));
        subscriptions.extend([
            cx.observe_in(&store, window, |view, store, window, cx| {
                crate::review::sync(view, window, cx);
                let gone = view.shown_tab.as_ref().is_some_and(|tab| !store.read(cx).sessions.contains_key(tab));
                let nucleus = crate::nucleus::shown(view, cx);
                let shown = view
                    .state(cx)
                    .and_then(|state| {
                        if nucleus { state.nucleus.shown_tab().map(String::as_str) } else { state.selected_tab() }
                    })
                    .map(String::from);
                let moved = nucleus && shown != view.shown_tab;
                view.shown_tab = shown;
                if view.palette.is_none() && view.rename.is_none() && (gone || moved || window.focused(cx).is_none()) {
                    view.focus_current(window, cx);
                }
                cx.notify();
            }),
            cx.observe_global::<settings::Settings>(|_, cx| cx.notify()),
            cx.observe_window_bounds(window, |view, window, cx| {
                let bounds = window.bounds();
                let rect = [
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                    f32::from(bounds.size.width),
                    f32::from(bounds.size.height),
                ];
                let id = view.workspace.clone();
                store::store(cx).update(cx, |store, cx| {
                    if let Some(target) = store.workspace_mut(&id) {
                        target.window.bounds = Some(rect);
                        store.schedule_save(cx);
                    }
                });
            }),
            cx.observe_window_activation(window, |view, window, cx| {
                if window.is_window_active() {
                    let id = view.workspace.clone();
                    let shown = view.visible_tabs(cx);
                    store::store(cx).update(cx, |store, cx| {
                        store.last_workspace = Some(id);
                        for tab in shown {
                            if let Some(session) = store.sessions.get(&tab) {
                                session.update(cx, |session, cx| {
                                    if session.terminal.claim() {
                                        cx.notify();
                                    }
                                    session.mark_seen(cx);
                                });
                            }
                        }
                        store.update_badge(cx);
                    });
                }
            }),
        ]);
        if store.read(cx).workspace(&workspace).is_some_and(|state| state.host.is_some())
            && let Some(uplink) = crate::uplink::uplink(cx)
        {
            subscriptions.push(cx.observe(&uplink, |_, _, cx| cx.notify()));
        }
        let id = workspace.clone();
        window.on_window_should_close(cx, move |window, cx| {
            crate::actions::close_workspace_window(&id, window, cx);
            false
        });
        WorkspaceView {
            workspace,
            focus: cx.focus_handle(),
            filters,
            rename: None,
            menu: None,
            menu_kept: Kept::new(motion::FAST),
            palette: None,
            palette_kept: Kept::new(motion::BASE),
            prompt_left: None,
            review_dialog: None,
            pointed: None,
            press: None,
            title_menu: None,
            title_menu_bounds: Default::default(),
            status_open: false,
            status_fade: Fade::new(motion::FAST),
            usage_open: false,
            usage_fade: Fade::new(motion::FAST),
            prompt_text: String::new(),
            switcher: None,
            panel: Default::default(),
            files: crate::file_view::Files { window: Some(window.window_handle()), ..Default::default() },
            resizing: None,
            view_drag: false,
            dock_bounds: Default::default(),
            pane_bounds: Default::default(),
            moving_note: None,
            drop_target: None,
            drop_area: Default::default(),
            dragging_titlebar: false,
            shown_tab: None,
            settings: None,
            settings_left: None,
            settings_fade: Fade::new(motion::BASE),
            memory: Default::default(),
            markup: None,
            markup_kept: Kept::new(motion::BASE),
            markup_drafts: Vec::new(),
            pairing_fade: Fade::new(motion::BASE),
            nucleus_strip: Default::default(),
            board: crate::board_view::Board::new(search, cx),
            idea_details: Default::default(),
            path_checks: Default::default(),
            flash: Default::default(),
            _subscriptions: subscriptions,
        }
    }

    pub fn theme(&self, cx: &App) -> Rc<crate::theme::Theme> {
        ui::theme_of(Some(&self.workspace), cx)
    }

    pub fn state<'a>(&self, cx: &'a App) -> Option<&'a Workspace> {
        store::store(cx).read(cx).workspace(&self.workspace)
    }

    pub fn store<'a>(&self, cx: &'a App) -> &'a Store {
        cx.global::<store::StoreHandle>().0.read(cx)
    }

    pub fn current_project_path(&self, cx: &App) -> Option<PathBuf> {
        let state = self.state(cx)?;
        if crate::nucleus::shown(self, cx) {
            let tab = state.nucleus.tabs.active();
            if let crate::nucleus_tabs::Tab::Session(id) = tab {
                return state.project_of(id).map(|project| project.path.clone());
            }
            if let Some(path) = tab.path() {
                return Some(path.to_path_buf());
            }
        }
        state.current_project().map(|project| project.path.clone())
    }

    pub fn selected_session(&self, cx: &App) -> Option<Entity<Session>> {
        let id = self.state(cx)?.selected_tab()?.to_string();
        self.store(cx).session(&id).cloned()
    }

    pub fn visible_tabs(&self, cx: &App) -> Vec<String> {
        self.state(cx).map(Workspace::visible_tabs).unwrap_or_default()
    }

    pub fn file_shown(&self, cx: &App) -> bool {
        self.state(cx).is_some_and(Workspace::file_shown)
    }

    pub fn focus_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::memory_view::focus(self, window, cx) {
            return;
        }
        if let Some(page) = &self.settings {
            crate::settings_view::focus(page, window, cx);
            return;
        }
        if let Some(markup) = self.markup.clone() {
            markup.update(cx, |markup, cx| markup.focus(window, cx));
            return;
        }
        if crate::nucleus::shown(self, cx) {
            if let Some(index) = self.state(cx).and_then(|state| state.nucleus.tabs.active_index()) {
                self.nucleus_strip.scroll_to_item(index + 1);
            }
            let tab = self.state(cx).and_then(|state| state.nucleus.shown_tab().cloned());
            self.shown_tab = tab.clone();
            if self.state(cx).is_some_and(|state| state.nucleus.tabs.active() == &crate::nucleus_tabs::Tab::Board) {
                window.focus(&self.board.focus, cx);
                return;
            }
            if crate::file_view::nucleus_editor(self, cx).is_some() {
                crate::file_view::focus_active(self, window, cx);
                return;
            }
            match tab.and_then(|id| self.store(cx).session(&id).cloned()) {
                Some(session) => session.update(cx, |session, cx| session.focus_view(window, cx)),
                None => window.focus(&self.focus, cx),
            }
            return;
        }
        if let Some(session) = self.selected_session(cx) {
            let focus = session.read(cx).focus.clone();
            window.focus(&focus, cx);
        } else if self.file_shown(cx) {
            crate::file_view::focus_active(self, window, cx);
        } else {
            window.focus(&self.focus, cx);
        }
    }

    pub fn select(&mut self, selected: Option<Selected>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.state(cx).and_then(|state| crate::nucleus::selection(state, selected.as_ref())) {
            if let Some(Selected::Project(path)) = &selected {
                store::store(cx).update(cx, |store, cx| store.refresh_conversations(path.clone(), cx));
            }
            crate::nucleus::select_tab(self, tab, window, cx);
            return;
        }
        let id = self.workspace.clone();
        crate::settings_view::leave(self, cx);
        crate::markup::open::leave(self, cx);
        store::store(cx).update(cx, |store, cx| store.select(&id, selected, cx));
        if let Some(path) = self.current_project_path(cx) {
            let path = path.clone();
            store::store(cx).update(cx, |store, cx| store.refresh_conversations(path, cx));
        }
        self.focus_current(window, cx);
        cx.notify();
    }

    pub fn reveal_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if crate::nucleus::reveal(self, id, window, cx) {
            return;
        }
        let panel = self
            .state(cx)
            .and_then(|state| state.project_of(id))
            .filter(|project| project.terminals.iter().any(|tab| tab == id))
            .map(|project| project.path.clone());
        let Some(path) = panel else {
            self.select_tab(id, window, cx);
            return;
        };
        let workspace = self.workspace.clone();
        let tab = id.to_string();
        if crate::nucleus::shown(self, cx) || self.current_project_path(cx).as_ref() != Some(&path) {
            self.select(Some(Selected::Project(path.clone())), window, cx);
        }
        store::store(cx).update(cx, |store, cx| {
            if let Some(project) = store.workspace_mut(&workspace).and_then(|state| state.project_mut(&path)) {
                project.active_terminal = Some(tab.clone());
                project.terminal_shown = true;
            }
            if let Some(session) = store.sessions.get(&tab) {
                session.update(cx, |session, _| session.attention = false);
            }
            store.changed(cx);
        });
        if let Some(session) = self.store(cx).session(id) {
            let focus = session.read(cx).focus.clone();
            window.focus(&focus, cx);
        }
    }

    pub fn select_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.select(Some(Selected::Tab(id.to_string())), window, cx);
    }

    pub fn open_menu(&mut self, position: Point<Pixels>, items: Vec<menu::Item>, cx: &mut Context<Self>) {
        self.place_menu(position, gpui::Anchor::TopLeft, false, items, cx);
    }

    pub fn open_list(
        &mut self,
        field: Bounds<Pixels>,
        items: Vec<menu::Item>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let below = window.viewport_size().height - field.bottom() > field.top();
        let (anchor, y) = match below {
            true => (gpui::Anchor::TopLeft, field.bottom()),
            false => (gpui::Anchor::BottomLeft, field.top()),
        };
        self.place_menu(gpui::point(field.left() - menu::TEXT, y), anchor, true, items, cx);
    }

    fn place_menu(
        &mut self,
        position: Point<Pixels>,
        anchor: gpui::Anchor,
        list: bool,
        items: Vec<menu::Item>,
        cx: &mut Context<Self>,
    ) {
        let picker = items.iter().find_map(|item| match item {
            menu::Item::React { session, index } => {
                let (session, index) = (session.clone(), *index);
                Some(cx.new(|_| crate::reactions::Picker::new(session, index)))
            }
            _ => None,
        });
        self.menu = Some(Rc::new(Menu { position, anchor, list, lit: Default::default(), items, picker }));
        cx.notify();
    }

    fn top_layer(&self, cx: &App) -> ui::Layer {
        let popup = self.menu.is_some() || self.palette.is_some() || self.switcher.is_some();
        if popup || self.status_open || self.usage_open || crate::uplink::pairing::is_open(&self.workspace, cx) {
            ui::Layer::Popup
        } else if self.settings.is_some() || self.memory.is_open() || self.markup.is_some() {
            ui::Layer::Dialog
        } else {
            ui::Layer::Window
        }
    }

    fn dismiss_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.switcher.take().is_some()
            || self.menu.take().is_some()
            || std::mem::take(&mut self.status_open)
            || std::mem::take(&mut self.usage_open)
        {
            cx.stop_propagation();
            self.focus_current(window, cx);
            cx.notify();
        }
    }

    pub fn show_palette(&mut self, palette: Entity<Palette>, window: &mut Window, cx: &mut Context<Self>) {
        self.review_dialog = None;
        cx.subscribe_in(&palette, window, |view, palette, event, window, cx| {
            if view.palette.as_ref() != Some(palette) {
                return;
            }
            match event {
                PaletteEvent::Confirm(item, alternate) => {
                    let run =
                        if *alternate { item.alternate.clone().unwrap_or(item.run.clone()) } else { item.run.clone() };
                    if item.stays {
                        run(view, window, cx);
                        palette.update(cx, |palette, cx| palette.confirmed(cx));
                        return;
                    }
                    view.palette = None;
                    view.focus_current(window, cx);
                    run(view, window, cx);
                    cx.notify();
                }
                PaletteEvent::Preview(item) => {
                    if let Some(preview) = item.preview.clone() {
                        preview(view, window, cx);
                    }
                }
                PaletteEvent::Text(text) => view.prompt_text = text.clone(),
                PaletteEvent::Dismiss => view.dismiss_palette(window, cx),
            }
        })
        .detach();
        let focus = palette.read(cx).input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.palette = Some(palette);
        cx.notify();
    }

    pub fn dismiss_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.take().is_some() {
            crate::settings::end_preview(cx);
            self.focus_current(window, cx);
            cx.notify();
        }
    }

    fn select_first_match(&mut self, kind: View, window: &mut Window, cx: &mut Context<Self>) {
        let Some(filter) = self.filters.get(&kind).cloned() else { return };
        let query = filter.read(cx).text.clone();
        if let Some(target) = crate::sidebar::first_match(self, &query, cx) {
            filter.update(cx, |input, cx| input.clear(cx));
            self.select(Some(target), window, cx);
        }
    }

    pub fn open_path(&mut self, path: &Path, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        crate::file_view::open_path(self, path, line, window, cx);
    }

    fn viewport(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = self.state(cx).cloned() else { return div().into_any_element() };
        if self.file_shown(cx) {
            return crate::file_view::render(self, window, cx);
        }
        match &state.selected {
            Some(Selected::Tab(id)) => match crate::splits::group(&state.layouts, id) {
                Some(index) => crate::splits_view::render(self, Some(&state.layouts[index]), id, window, cx),
                None if self.store(cx).session(id).is_some() => crate::splits_view::render(self, None, id, window, cx),
                None => crate::overview::empty(self, cx),
            },
            Some(Selected::Project(path)) => crate::overview::project(self, path, cx),
            None => crate::overview::empty(self, cx),
        }
    }
}

impl Focusable for WorkspaceView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.menu.is_none() {
            self.title_menu = None;
        }
        if !cx.has_active_drag() {
            self.drop_target = None;
            self.view_drag = false;
        }
        settings::begin_draw(&self.workspace, cx);
        ui::begin_draw(self.top_layer(cx), cx);
        crate::spinner::begin_draw(window, cx);
        let theme = ui::theme(cx);
        let ui_size = settings::here(cx).ui_font_size();
        if self.state(cx).is_none() {
            return div().into_any_element();
        }
        self.status_fade.follow(self.status_open, window, cx);
        self.usage_fade.follow(self.usage_open, window, cx);
        let nucleus = crate::nucleus::shown(self, cx);
        let tabs = nucleus.then(|| crate::nucleus_tabs::render(self, window, cx));
        let body = if nucleus {
            crate::nucleus_view::render(self, window, cx)
        } else {
            let terminal = crate::panel::terminal_panel(self, window, cx);
            let content = self.viewport(window, cx);
            let status = crate::statusbar::render(self, window, cx);
            let viewport = div()
                .flex()
                .flex_col()
                .size_full()
                .child(div().flex_1().min_h_0().child(content))
                .children(status)
                .children(terminal)
                .into_any_element();
            crate::docks_view::render(self, viewport, window, cx)
        };
        let settings = crate::settings_view::layer(self, window, cx);
        let memory = crate::memory_view::layer(self, window, cx);
        let markup = crate::markup::open::layer(self, window, cx);
        let mut root = div()
            .id("workspace")
            .key_context("Workspace")
            .track_focus(&self.focus)
            .capture_any_mouse_down(cx.listener(|view, _, _, cx| {
                let id = view.workspace.clone();
                store::store(cx).update(cx, |store, _| store.last_workspace = Some(id));
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            .font_family(FONT)
            .text_size(px(ui_size))
            .line_height(px(settings::here(cx).ui_line(1.5)))
            .on_drop(cx.listener(|view, paths: &gpui::ExternalPaths, window, cx| {
                crate::actions::drop_folders(view, paths, window, cx)
            }))
            .on_drag_move(keep_drop)
            .on_drag_move(cx.listener(|_, event: &gpui::DragMoveEvent<crate::file_ops::DraggedPath>, window, cx| {
                let path = event.drag(cx).path.clone();
                drag_out(event.bounds, event.event.position, &path, window, cx);
            }))
            .on_drag_move(cx.listener(
                |view, event: &gpui::DragMoveEvent<crate::file_view::DraggedFile>, window, cx| {
                    let (file, commit) = crate::file_view::spec_parts(&event.drag(cx).file);
                    if let (Some(project), None) = (view.current_project_path(cx), commit) {
                        let path = project.join(file);
                        drag_out(event.bounds, event.event.position, &path, window, cx);
                    }
                },
            ))
            .on_drag_move(cx.listener(|view, _: &gpui::DragMoveEvent<crate::docks_view::DraggedView>, _, cx| {
                if !view.view_drag {
                    view.view_drag = true;
                    cx.notify();
                }
            }))
            .on_modifiers_changed(cx.listener(crate::switcher::modifiers_changed))
            .capture_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && event.keystroke.modifiers == gpui::Modifiers::default() {
                    view.dismiss_popup(window, cx);
                }
            }))
            .capture_action(cx.listener(|view, _: &crate::text_input::Cancel, window, cx| {
                view.dismiss_popup(window, cx);
            }))
            .child(crate::titlebar::render(self, window, cx))
            .children(crate::uplink::lost::strips(self, cx))
            .children(tabs)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .children(settings)
                    .children(memory)
                    .children(markup),
            )
            .children(crate::resize::capture(self, cx));
        root = crate::actions::register(crate::uplink::blocked::guard(root, cx), nucleus, cx);
        if matches!(window.window_decorations(), gpui::Decorations::Client { .. }) {
            root = root.children(resize_edges());
        }
        let menu = self.menu_kept.follow(self.menu.as_ref(), |old, new| old.position == new.position, window, cx);
        if let Some((menu, pose)) = menu {
            let above = if self.title_menu.is_some() { menu.position.y } else { menu::MARGIN };
            let room = window.viewport_size().height - above - menu::MARGIN;
            root = root.child(menu::render(&menu, room, pose, cx));
        }
        let place = |palette: &Entity<Palette>| palette.read(cx).anchor;
        let palette = self.palette_kept.follow(self.palette.as_ref(), |old, new| place(old) == place(new), window, cx);
        if let Some((palette, pose)) = palette {
            let content =
                div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(palette.clone());
            let content = pose.place(content, -motion::NEAR);
            let content = div().child(content);
            let backdrop =
                div().id("palette-backdrop").absolute().top_0().left_0().size_full().occlude().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|view, _, window, cx| view.dismiss_palette(window, cx)),
                );
            let below = palette.read(cx).below;
            let backdrop = match palette.read(cx).anchor {
                Some(position) => backdrop.child(
                    gpui::anchored()
                        .position(position)
                        .anchor(if below { gpui::Anchor::TopLeft } else { gpui::Anchor::BottomLeft })
                        .snap_to_window_with_margin(px(8.0))
                        .child(content),
                ),
                None => backdrop.flex().justify_center().pt(px(60.0)).child(content),
            };
            root = root.child(deferred(pose.veil(backdrop)).with_priority(1));
        }
        if let Some(switcher) = &self.switcher {
            root = root.child(crate::switcher::render(self, switcher, cx));
        }
        if let Some(pairing) = crate::uplink::pairing::render(self, window, cx) {
            root = root.child(deferred(pairing).with_priority(2));
        }
        self.prompt_left.take_if(|prompt| prompt.read(cx).gone());
        if let Some(prompt) = self.prompt_left.clone() {
            root = root.child(deferred(div().absolute().top_0().left_0().size_full().child(prompt)).with_priority(3));
        }
        root.into_any_element()
    }
}

fn resize_edges() -> Vec<gpui::Stateful<gpui::Div>> {
    use gpui::{CursorStyle, ResizeEdge};
    let edge = |id: &'static str, edge: ResizeEdge, cursor: CursorStyle| {
        div().id(id).absolute().occlude().cursor(cursor).on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.start_window_resize(edge);
            cx.stop_propagation();
        })
    };
    vec![
        edge("resize-top", ResizeEdge::Top, CursorStyle::ResizeUpDown).top_0().left_0().w_full().h(px(3.0)),
        edge("resize-bottom", ResizeEdge::Bottom, CursorStyle::ResizeUpDown).bottom_0().left_0().w_full().h(px(3.0)),
        edge("resize-left", ResizeEdge::Left, CursorStyle::ResizeLeftRight).top_0().left_0().h_full().w(px(3.0)),
        edge("resize-right", ResizeEdge::Right, CursorStyle::ResizeLeftRight).top_0().right_0().h_full().w(px(3.0)),
    ]
}

fn keep_drop(event: &gpui::DragMoveEvent<gpui::ExternalPaths>, window: &mut Window, cx: &mut App) {
    if window.last_input_was_keyboard() {
        let moved = event.event.clone();
        window.defer(cx, move |window, cx| {
            window.dispatch_event(gpui::PlatformInput::MouseMove(moved), cx);
        });
    }
}

fn drag_out(
    bounds: gpui::Bounds<Pixels>,
    position: Point<Pixels>,
    path: &std::path::Path,
    window: &mut Window,
    cx: &mut App,
) {
    if !bounds.contains(&position) && crate::drag_out::start(path, cx) {
        cx.stop_active_drag(window);
    }
}

#[cfg(test)]
mod tests {
    use gpui::{ExternalPaths, FileDropEvent};

    use super::*;

    struct Target(usize);

    impl Render for Target {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let taken = cx.listener(|target, paths: &ExternalPaths, _, _| target.0 += paths.paths().len());
            div().size_full().on_drag_move(keep_drop).child(div().id("target").size_full().on_drop(taken))
        }
    }

    #[gpui::test]
    fn takes_a_file_dropped_right_after_typing(cx: &mut gpui::TestAppContext) {
        let (target, cx) = cx.add_window_view(|_, _| Target(0));
        cx.simulate_keystrokes("a");
        let position = point(px(20.0), px(20.0));
        let paths = ExternalPaths(vec![PathBuf::from("/tmp/tour.mp4")].into());
        cx.simulate_event(FileDropEvent::Entered { position, paths });
        cx.simulate_event(FileDropEvent::Submit { position });
        assert_eq!(target.read_with(cx, |target, _| target.0), 1);
    }
}
