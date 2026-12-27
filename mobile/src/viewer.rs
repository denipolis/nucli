use gpui::prelude::FluentBuilder;
use gpui::{
    AnimationExt, AnyElement, ClipboardItem, Context, Div, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use nucli_core::icons;
use nucli_core::spinner;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::{RemoteChange, Response};
use nucli_core::uplink::wire::Key;

use crate::home::{Home, Screen};
use crate::page_view::is_markdown;
use crate::sheet::{Sheet, action, copy};
use crate::ui::small;
use crate::{haptic, prefs, ui};

fn name_of(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

fn notice(text: impl Into<SharedString>, theme: &Theme) -> Div {
    div().child(ui::hint(text, theme).py(px(24.0)))
}

impl Home {
    fn viewer(&self, title: String, body: AnyElement, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div().flex_1().min_h_0().flex().flex_col().child(self.back_bar(title, theme, cx)).child(body).into_any_element()
    }

    pub fn file(&mut self, path: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let formatted = is_markdown(path) && prefs::get(cx).formatted && self.target.is_none();
        let page = if formatted { self.page(cx) } else { None };
        let side = |label: &'static str, value: bool| {
            let on = value == formatted;
            ui::focusable(label, theme)
                .flex_none()
                .px(px(8.0))
                .py(px(6.0))
                .text_size(small())
                .text_color(if on { theme.on_accent } else { theme.muted })
                .when(on, |this| this.bg(theme.accent))
                .child(label)
                .on_click(cx.listener(move |home, _, _, cx| {
                    home.target = None;
                    prefs::update(cx, |prefs| prefs.formatted = value)
                }))
        };
        let switch = is_markdown(path)
            .then(|| div().flex().flex_none().child(side("Formatted", true)).child(side("Source", false)));
        let truncated = matches!(&self.view, Some(Response::File { truncated: true, .. }));
        let body = match (&self.view, page) {
            (_, Some(page)) => div().flex_1().min_h_0().child(page).into_any_element(),
            _ => self.code_view(theme, cx),
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.code_bar(path, None, switch, theme, cx))
            .child(body)
            .when(truncated, |this| {
                this.child(ui::hint("Only the first megabyte is shown.", theme).border_t_1().border_color(theme.border))
            })
            .children(self.code_foot(theme, cx))
            .into_any_element()
    }

    pub fn diff(&mut self, path: &str, commit: Option<String>, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if matches!(self.view, Some(Response::File { .. })) {
            return self.file(path, theme, cx);
        }
        let change = self.walk.iter().find(|change| change.path == path);
        let counts = change.map(|change| ui::diff(change.added, change.removed, theme));
        let body = div().flex_1().min_h_0().flex().flex_col().child(self.code_view(theme, cx));
        let way = self.way;
        let body = match way == 0.0 || ui::reduced_motion() {
            true => body.into_any_element(),
            false => body
                .relative()
                .with_animation(
                    SharedString::from(format!("step:{path}:{}", self.view.is_some())),
                    ui::motion(),
                    move |this, delta| this.left(px(way * 48.0 * (1.0 - delta))).opacity(delta),
                )
                .into_any_element(),
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.code_bar(path, commit, counts, theme, cx))
            .child(body)
            .children(self.code_foot(theme, cx))
            .into_any_element()
    }

    fn code_view(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        match (&self.view, &self.code) {
            (Some(Response::Failed { reason }), _) => notice(reason.clone(), theme).into_any_element(),
            (Some(Response::File { binary: true, .. }), _) => {
                notice("This is a binary file.", theme).into_any_element()
            }
            (Some(_), Some(code)) => code.view(self.notes_here(), self.target, cx),
            (Some(_), None) => div().into_any_element(),
            (None, _) => self.loading(theme).into_any_element(),
        }
    }

    fn code_bar(
        &self,
        path: &str,
        commit: Option<String>,
        extra: Option<Div>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let name = name_of(path);
        let folder = path.strip_suffix(&name).unwrap_or_default().trim_end_matches('/').to_string();
        let commit = commit.map(|hash| hash.chars().take(7).collect::<String>());
        let detail = [Some(folder), commit].into_iter().flatten().filter(|part| !part.is_empty()).collect::<Vec<_>>();
        ui::bar(theme)
            .child(
                ui::button("back", icons::CHEVRON_LEFT, theme)
                    .on_click(cx.listener(|home, _, window, cx| home.back(window, cx))),
            )
            .child(ui::headline(name, detail.join(" · "), theme))
            .children(extra)
            .children(
                self.busy
                    .map(|word| div().flex_none().px(px(10.0)).text_color(theme.accent).child(spinner::loading(word))),
            )
            .child(ui::button("more", icons::ELLIPSIS, theme).on_click(cx.listener(|home, _, _, cx| {
                if let Some(sheet) = home.code_menu(cx) {
                    home.show(sheet, cx)
                }
            })))
    }

    fn code_menu(&self, cx: &Context<Self>) -> Option<Sheet> {
        let change = |path: &str| self.walk.iter().find(|change| change.path == path).cloned();
        match &self.screen {
            Screen::File { key, project, path } if self.link.read(cx).control(key) => {
                Some(self.entry_menu(*key, project, path, false))
            }
            Screen::Diff { key, project, path, commit: None } if self.link.read(cx).control(key) => {
                Some(self.diff_menu(*key, project, path, change(path)))
            }
            Screen::Diff { key, project, path, commit: Some(hash) } if self.link.read(cx).control(key) => {
                let change = change(path).unwrap_or_else(|| RemoteChange { path: path.clone(), ..Default::default() });
                Some(self.commit_file_menu(*key, project, hash, &change))
            }
            Screen::File { path, .. } | Screen::Diff { path, .. } => {
                Some(Sheet::Menu { title: path.clone(), items: vec![copy("Copy path", path.clone())] })
            }
            _ => None,
        }
    }

    fn code_foot(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let (Screen::File { key, project, path } | Screen::Diff { key, project, path, .. }) = &self.screen else {
            return None;
        };
        let control = self.link.read(cx).control(key);
        let foot = || {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.0))
                .min_h(px(56.0))
                .px(px(8.0))
                .py(px(6.0))
                .border_t_1()
                .border_color(theme.border)
                .bg(theme.surface)
        };
        if let Some(lines) = self.code.as_ref().and_then(|code| code.picked()) {
            let place = if lines.from == lines.to { "Line" } else { "Lines" };
            return Some(
                foot()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pl(px(8.0))
                            .truncate()
                            .text_color(theme.muted)
                            .child(format!("{place} {}", lines.place())),
                    )
                    .child(
                        ui::secondary("copy-lines", icons::COPY, "Copy", theme)
                            .flex_none()
                            .on_click(cx.listener(|home, _, _, cx| home.copy_picked(cx))),
                    )
                    .when(control, |this| {
                        this.child(
                            ui::primary("note", icons::NOTE, "Note", theme)
                                .flex_none()
                                .on_click(cx.listener(|home, _, window, cx| home.write_note(window, cx))),
                        )
                    })
                    .child(ui::button("unpick", icons::CROSS, theme).text_color(theme.faint).on_click(cx.listener(
                        |home, _, _, cx| {
                            if let Some(code) = &mut home.code {
                                code.drop_pick();
                            }
                            cx.notify();
                        },
                    ))),
            );
        }
        let notes = if control { self.notes_of(*key, project) } else { 0 };
        let steps = self.walk.len();
        if notes == 0 && steps < 2 {
            return None;
        }
        let (key, project) = (*key, project.clone());
        let at = self.walk.iter().position(|change| change.path == *path).unwrap_or_default();
        let arrow = |id: &'static str, glyph: &'static str, to: Option<usize>| {
            ui::button(id, glyph, theme)
                .text_color(if to.is_some() { theme.accent } else { theme.faint })
                .on_click(cx.listener(move |home, _, _, cx| home.walk_to(to, cx)))
        };
        let (before, after) = (at.checked_sub(1), Some(at + 1).filter(|next| *next < steps));
        let list = (steps > 1).then(|| {
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .child(arrow("before", icons::CHEVRON_LEFT, before))
                .child(
                    ui::focusable("walk", theme)
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .h(px(44.0))
                        .px(px(4.0))
                        .child(format!("{} of {steps}", at + 1))
                        .child(div().text_color(theme.faint).child(icons::CHEVRON_UP))
                        .on_click(cx.listener(|home, _, _, cx| home.walk_menu(cx))),
                )
                .child(arrow("after", icons::CHEVRON_RIGHT, after))
        });
        Some(foot().child(list.unwrap_or_else(|| div().flex_1())).when(notes > 0, |this| {
            this.child(
                ui::primary("send-notes", icons::SEND, format!("Send {}", ui::count(notes, "note")), theme)
                    .flex_none()
                    .on_click(cx.listener(move |home, _, _, cx| home.send_notes(key, &project, cx))),
            )
        }))
    }

    fn copy_picked(&mut self, cx: &mut Context<Self>) {
        let Some(code) = &mut self.code else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(code.picked_text()));
        code.drop_pick();
        self.say("Copied");
        cx.notify();
    }

    pub fn go_diff(
        &mut self,
        (key, project, path): (Key, String, String),
        commit: Option<String>,
        walk: Vec<RemoteChange>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go(Screen::Diff { key, project, path, commit }, window, cx);
        for change in walk {
            if !self.walk.iter().any(|known| known.path == change.path) {
                self.walk.push(change);
            }
        }
    }

    fn walk_to(&mut self, to: Option<usize>, cx: &mut Context<Self>) {
        let Screen::Diff { path, .. } = &mut self.screen else { return };
        let Some((at, change)) = to.and_then(|to| Some((to, self.walk.get(to)?))) else { return };
        let before = self.walk.iter().position(|change| change.path == *path).unwrap_or_default();
        haptic::select();
        self.way = if at < before { -1.0 } else { 1.0 };
        *path = change.path.clone();
        (self.view, self.code, self.page, self.target) = (None, None, None, None);
        self.load(cx);
        cx.notify();
    }

    fn walk_menu(&mut self, cx: &mut Context<Self>) {
        let files = self.walk.iter().enumerate().map(|(index, change)| {
            let counts = [(change.added, '+'), (change.removed, '-')].map(|(count, sign)| match count {
                0 => String::new(),
                count => format!("  {sign}{count}"),
            });
            action(format!("{}{}", name_of(&change.path), counts.concat()), move |home, _, cx| {
                home.walk_to(Some(index), cx)
            })
        });
        let sheet = Sheet::Menu { title: ui::count(self.walk.len(), "file"), items: files.collect() };
        self.show(sheet, cx);
    }

    pub fn commit(&mut self, key: Key, project: &str, hash: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let short: String = hash.chars().take(7).collect();
        let body = match self.view.clone() {
            None => self.loading(theme).into_any_element(),
            Some(Response::Failed { reason }) => notice(reason, theme).into_any_element(),
            Some(Response::Commit { date, message, stats, changes }) => {
                let mut list = div()
                    .flex()
                    .flex_col()
                    .child(div().px(px(16.0)).pt(px(12.0)).pb(px(8.0)).child(message.trim().to_string()))
                    .child(ui::label_value("Commit", div().truncate().child(hash.to_string()), theme))
                    .child(ui::label_value("Date", div().truncate().child(date), theme))
                    .when(!stats.is_empty(), |this| this.child(ui::hint(stats, theme)))
                    .child(ui::section(format!("Files {}", changes.len()), theme));
                for change in &changes {
                    list = list.child(self.change_row(key, project, change, Some(hash.to_string()), theme, cx));
                }
                ui::scroll("Commit", &self.scroll).child(list).into_any_element()
            }
            Some(_) => div().into_any_element(),
        };
        self.viewer(format!("Commit {short}"), body, theme, cx)
    }
}
