use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Direction, Line, Point as GridPoint};
use alacritty_terminal::term::search::{RegexIter, RegexSearch};
use gpui::{
    AnyElement, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::icons;
use crate::motion;
use crate::session::Session;
use crate::text_input::{InputEvent, TextInput};
use crate::ui;

pub const MAX_MATCHES: usize = 2000;

pub struct Find {
    pub input: Entity<TextInput>,
    pub matches: Vec<(GridPoint, GridPoint)>,
    pub current: usize,
    pub searched: Instant,
}

pub fn escape(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    for character in query.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(character) {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

impl Session {
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(find) = &self.view.find {
            window.focus(&find.input.focus_handle(cx), cx);
            return;
        }
        let selected = if self.chat.shown { self.selected_text() } else { self.terminal.selection_text() };
        let selected = selected.filter(|text| !text.contains('\n'));
        let input = cx.new(|cx| {
            let mut input = TextInput::new("find", cx);
            if let Some(text) = &selected {
                input.set_text(text, cx);
            }
            input
        });
        cx.subscribe_in(&input, window, |session, _, event, window, cx| match event {
            InputEvent::Changed => session.run_search(true, cx),
            InputEvent::Submit | InputEvent::Down => session.find_step(1, cx),
            InputEvent::Up => session.find_step(-1, cx),
            InputEvent::Cancel => session.close_find(window, cx),
            InputEvent::NextField => {}
        })
        .detach();
        window.focus(&input.focus_handle(cx), cx);
        self.view.find = Some(Find { input, matches: Vec::new(), current: 0, searched: Instant::now() });
        self.run_search(true, cx);
    }

    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.found_count();
        self.view.find_left = self.view.find.take().map(|find| (find, count));
        self.chat.found.clear();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn run_search(&mut self, jump: bool, cx: &mut Context<Self>) {
        if self.chat.shown {
            return self.search_chat(jump, cx);
        }
        let Some(find) = self.view.find.as_mut() else { return };
        let query = find.input.read(cx).text.clone();
        find.searched = Instant::now();
        find.matches.clear();
        if !query.is_empty()
            && let Ok(mut regex) = RegexSearch::new(&escape(&query))
        {
            let term = self.terminal.term.lock();
            let grid = term.grid();
            let top = GridPoint::new(Line(-(grid.history_size() as i32)), Column(0));
            let bottom = GridPoint::new(Line(grid.screen_lines() as i32 - 1), Column(grid.columns() - 1));
            find.matches = RegexIter::new(top, bottom, Direction::Right, &*term, &mut regex)
                .take(MAX_MATCHES)
                .map(|found| (*found.start(), *found.end()))
                .collect();
        }
        if find.current >= find.matches.len() {
            find.current = find.matches.len().saturating_sub(1);
        }
        if jump {
            find.current = find.matches.len().saturating_sub(1);
            self.reveal_match();
        }
        cx.notify();
    }

    pub fn refresh_search(&mut self, cx: &mut Context<Self>) {
        let due = self.view.find.as_ref().is_some_and(|find| find.searched.elapsed() > Duration::from_millis(250));
        if due {
            self.run_search(false, cx);
        }
    }

    pub fn find_step(&mut self, delta: i32, cx: &mut Context<Self>) {
        let count = self.found_count() as i32;
        let Some(find) = self.view.find.as_mut() else { return };
        if count == 0 {
            return;
        }
        find.current = (find.current as i32 + delta).rem_euclid(count) as usize;
        self.reveal_match();
        cx.notify();
    }

    fn found_count(&self) -> usize {
        match &self.view.find {
            Some(_) if self.chat.shown => self.chat.found.len(),
            Some(find) => find.matches.len(),
            None => 0,
        }
    }

    fn reveal_match(&mut self) {
        if self.chat.shown {
            return self.reveal_chat_match();
        }
        let Some(find) = self.view.find.as_ref() else { return };
        if let Some((start, _)) = find.matches.get(find.current) {
            let mut term = self.terminal.term.lock();
            term.scroll_to_point(*start);
            let row = (start.line.0 + term.grid().display_offset() as i32).max(0) as usize;
            self.view.viewport.reveal(start.column.0, row);
        }
    }

    pub fn find_bar(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pose = self.view.find_fade.follow(self.view.find.is_some(), window, cx);
        if pose.is_none_or(|pose| pose.open) {
            self.view.find_left = None;
        }
        let left = self.view.find_left.as_ref().map(|(find, count)| (find, *count));
        let (find, count) = self.view.find.as_ref().map(|find| (find, self.found_count())).or(left)?;
        let theme = ui::theme(cx);
        let label = if count == 0 {
            "0/0".to_string()
        } else {
            format!("{}/{}{}", find.current + 1, count, if count == MAX_MATCHES { "+" } else { "" })
        };
        let button = |id: &'static str, glyph: &'static str| {
            div().id(id).px(px(4.0)).text_color(theme.muted).hover(|style| style.text_color(theme.accent)).child(glyph)
        };
        let place = div().absolute().top(px(4.0)).right(px(12.0)).w(px(320.0));
        let bar = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(6.0))
            .bg(theme.elevated)
            .border_1()
            .border_color(theme.accent)
            .font_family(crate::settings::FONT)
            .text_size(px(crate::settings::here(cx).ui_font_size()))
            .child(div().flex_1().min_w_0().child(find.input.clone()))
            .child(div().flex_none().text_color(theme.muted).child(label))
            .child(
                button("find-previous", icons::ARROW_UP)
                    .on_click(cx.listener(|session, _, _, cx| session.find_step(-1, cx))),
            )
            .child(
                button("find-next", icons::ARROW_DOWN)
                    .on_click(cx.listener(|session, _, _, cx| session.find_step(1, cx))),
            )
            .child(
                button("find-close", icons::CLOSE)
                    .on_click(cx.listener(|session, _, window, cx| session.close_find(window, cx))),
            );
        Some(place.child(pose?.show(bar, -motion::NEAR)).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_regex_syntax() {
        assert_eq!(escape("a.b(c)"), "a\\.b\\(c\\)");
        assert_eq!(escape("plain text"), "plain text");
    }
}
