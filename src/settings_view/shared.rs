use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, Div, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};

use super::row::{Line, Press, Sheet, act, revealer};
use crate::connections::{self, Ask, Connection, End};
use crate::settings_list::found;
use crate::store;
use crate::theme::Theme;
use crate::uplink;
use crate::uplink::devices::Access;
use crate::window::WorkspaceView;
use crate::{icons, spinner};

const TITLE: &str = "Shared workspaces";
const WORDS: &str = "Nucleus Shared workspaces connect connection connected mark other computer Uplink";
const ABOUT: &str = "A mark connects two workspaces: the Nucleus of each knows the other one, reads what goes on there and has the same tools there as at home, with the settings of that workspace. Both can ask each other. Without a mark it does not know that the other one exists.";
const ALONE: &str = "There is only this workspace. A second one, or a paired computer, shows up here to be connected.";

#[derive(Default)]
pub struct State {
    over: Option<(usize, usize)>,
    column: usize,
}

#[derive(Clone, Debug, PartialEq)]
struct Side {
    end: End,
    name: String,
    device: String,
    online: bool,
}

struct Group {
    glyph: &'static str,
    title: String,
    state: String,
    online: bool,
    sides: Vec<Side>,
}

#[derive(Clone, Debug, PartialEq)]
enum Bond {
    Same,
    Far(String),
    Off,
    Locked(String),
    Mine { opens: bool },
    Theirs(String),
    Both(String),
}

pub fn is_meant(query: &str) -> bool {
    !query.is_empty() && found(WORDS, query)
}

impl Side {
    fn place(&self) -> String {
        match &self.end.computer {
            Some(_) => format!("{} on {}", self.name, self.device),
            None => self.name.clone(),
        }
    }
}

fn groups(cx: &App) -> Vec<Group> {
    let store = store::store(cx).read(cx);
    let here = connections::this_computer(cx);
    let side = |computer: Option<&String>, id: &str, name: &str, device: &str, online| Side {
        end: End { computer: computer.cloned(), id: id.into() },
        name: name.into(),
        device: device.into(),
        online,
    };
    let own = store.workspaces.iter().map(|state| side(None, &state.id, &state.name, &here, true)).collect();
    let mut groups = vec![Group {
        glyph: icons::WINDOW,
        title: "This computer".into(),
        state: String::new(),
        online: true,
        sides: own,
    }];
    let Some(uplink) = uplink::uplink(cx) else { return groups };
    let uplink = uplink.read(cx);
    for device in uplink.devices.iter().filter(|device| !device.blocked) {
        let Some(key) = device.public() else { continue };
        let known = uplink.known(&key);
        let online = known.is_some_and(|(_, since)| since.is_none());
        let computer = Some(&device.key);
        let mut sides: Vec<Side> = known
            .iter()
            .flat_map(|(catalog, _)| &catalog.workspaces)
            .map(|there| side(computer, &there.id, &there.name, &device.name, online))
            .collect();
        for mark in store.connections.iter().filter(|mark| mark.computer.as_ref() == computer) {
            if !sides.iter().any(|side| side.end.id == mark.other) {
                sides.push(side(computer, &mark.other, &mark.name, &device.name, false));
            }
        }
        if sides.is_empty() {
            continue;
        }
        let state = match known {
            Some((_, None)) => "online".into(),
            Some((_, Some(at))) => format!("offline since {}", connections::since(at)),
            None => "offline".into(),
        };
        groups.push(Group { glyph: icons::os(&device.os), title: device.name.clone(), state, online, sides });
    }
    groups
}

fn bond(row: &Side, column: &Side, asks: &[Ask], cx: &App) -> Bond {
    if row.end == column.end {
        return Bond::Same;
    }
    let store = store::store(cx).read(cx);
    let (here, there) = match (&row.end.computer, &column.end.computer) {
        (None, None) => {
            return match store.connection(&row.end.id, None, &column.end.id) {
                Some(_) => Bond::Both(String::new()),
                None => Bond::Off,
            };
        }
        (Some(a), Some(b)) if a == b => {
            return Bond::Far(format!("Both are on {}, so their mark is set there.", row.device));
        }
        (Some(_), Some(_)) => return Bond::Far("They are on two other computers, so their mark is set there.".into()),
        (None, _) => (row, column),
        _ => (column, row),
    };
    let device = &there.device;
    let Some((uplink, key)) = uplink::uplink(cx).map(|uplink| uplink.read(cx)).zip(there.end.key()) else {
        return Bond::Locked("Uplink is off.".into());
    };
    let controls = uplink.known(&key).is_some_and(|(catalog, _)| catalog.control);
    let controlled = uplink.device(&key).is_some_and(|device| device.access == Access::Control);
    if let Some(mark) = store.connection(&here.end.id, there.end.computer.as_deref(), &there.end.id) {
        return match mark.agreed {
            false => Bond::Mine { opens: controls && there.online },
            true if !there.online || controls && controlled => Bond::Both(String::new()),
            true if controls => Bond::Both(format!("{device} may only watch here, so its Nucleus reads nothing here.")),
            true => Bond::Both(format!("{device} lets this computer only watch, so your Nucleus reads nothing there.")),
        };
    }
    let asked = asks.iter().find(|ask| ask.workspace == here.end.id && ask.key == key && ask.from == there.end.id);
    if let Some(ask) = asked {
        return Bond::Theirs(ask.id());
    }
    let shared = store.workspace(&here.end.id).is_some_and(|state| uplink::workspace_shared(state, cx));
    match () {
        _ if !there.online => Bond::Locked(format!("{device} is offline. A new mark needs it online.")),
        _ if there.end.id.is_empty() => {
            Bond::Locked(format!("Nucli on {device} is too old for this. Update it there."))
        }
        _ if !shared => Bond::Locked(format!("{} is not shared over Uplink.", here.name)),
        _ if !controls && !controlled => Bond::Locked(format!(
            "This computer and {device} only watch each other. Allow control in Settings › Uplink."
        )),
        _ => Bond::Off,
    }
}

fn press(row: Side, column: Side, cx: &mut App) {
    let asks = uplink::uplink(cx).map(|uplink| uplink.read(cx).asks(cx)).unwrap_or_default();
    let bond = bond(&row, &column, &asks, cx);
    let (here, there) = if row.end.computer.is_none() { (&row, &column) } else { (&column, &row) };
    let computer = there.end.computer.clone();
    let store = store::store(cx);
    match bond {
        Bond::Off => {
            let mark = Connection {
                workspace: here.end.id.clone(),
                agreed: computer.is_none(),
                name: if computer.is_some() { there.name.clone() } else { String::new() },
                computer,
                other: there.end.id.clone(),
            };
            store.update(cx, |store, cx| store.connect(mark, &there.device, cx));
        }
        Bond::Theirs(ask) => {
            connections::answer(&here.end.id, &ask, true, cx);
        }
        Bond::Mine { opens: true } if row.end.computer.is_some() => {
            if let Some(key) = there.end.key() {
                uplink::sidebar::open_workspace(key, there.name.clone(), cx);
            }
        }
        Bond::Mine { .. } | Bond::Both(_) => store.update(cx, |store, cx| {
            store.disconnect(&here.end.id, computer.as_deref(), &there.end.id, &there.device, cx)
        }),
        Bond::Same | Bond::Far(_) | Bond::Locked(_) => {}
    }
}

fn words(bond: &Bond, row: &Side, column: &Side, theme: &Theme) -> (&'static str, String, Hsla) {
    let device = row.end.computer.as_ref().map_or(&column.device, |_| &row.device);
    match bond {
        Bond::Same => ("", String::new(), theme.faint),
        Bond::Far(text) | Bond::Locked(text) => ("", text.clone(), theme.muted),
        Bond::Off => ("", "not connected".into(), theme.muted),
        Bond::Mine { opens: false } => (icons::CLOCK, format!("waits for a yes on {device}"), theme.orange),
        Bond::Mine { opens: true } => {
            (icons::CLOCK, format!("waits for a yes on {device}. A click on the clock opens its window"), theme.orange)
        }
        Bond::Theirs(_) => (icons::CLOCK, format!("{device} asks. A click says yes"), theme.orange),
        Bond::Both(limit) if limit.is_empty() => (icons::CHECK, "connected".into(), theme.accent),
        Bond::Both(limit) => (icons::CHECK, format!("connected. {limit}"), theme.accent),
    }
}

fn face(bond: &Bond, own: bool, size: f32, theme: &Theme) -> Div {
    let frame = || div().flex().items_center().justify_center().size(px(size)).border_1();
    let glyph = |glyph: &'static str| div().text_size(px((size * 0.6).round())).child(spinner::text(glyph));
    let on =
        || frame().bg(theme.accent).border_color(theme.accent).text_color(theme.on_accent).child(glyph(icons::CHECK));
    let clock = || frame().border_color(theme.orange).text_color(theme.orange).child(glyph(icons::CLOCK));
    match (bond, own) {
        (Bond::Same, _) => div(),
        (Bond::Far(_), _) => div().text_color(theme.faint).child("·"),
        (Bond::Off, _) => frame().border_color(theme.faint),
        (Bond::Locked(_), _) => frame().border_color(theme.faint).opacity(0.4),
        (Bond::Both(_), _) | (Bond::Mine { .. }, true) | (Bond::Theirs(_), false) => on(),
        (Bond::Mine { .. }, false) | (Bond::Theirs(_), true) => clock(),
    }
}

fn point(view: &mut WorkspaceView, cell: Option<(usize, usize)>, cx: &mut Context<WorkspaceView>) {
    if let Some(page) = &mut view.settings
        && page.shared.over != cell
    {
        page.shared.over = cell;
        cx.notify();
    }
}

fn legend(theme: &Theme) -> Div {
    let line = |glyph: &'static str, color: Hsla, text: &'static str| {
        div()
            .flex()
            .gap(px(6.0))
            .child(div().flex_none().text_color(color).child(spinner::text(glyph)))
            .child(div().min_w_0().child(text))
    };
    div()
        .flex()
        .flex_col()
        .text_color(theme.muted)
        .child(line(icons::CHECK, theme.accent, "connected, both know each other"))
        .child(line(icons::CLOCK, theme.orange, "one side has not agreed yet"))
        .child("empty: not connected")
        .child(line("·", theme.faint, "set on the other computer"))
}

pub fn table(view: &mut WorkspaceView, sheet: &mut Sheet, cx: &mut Context<WorkspaceView>) {
    sheet.heading(TITLE, Vec::new());
    let theme = sheet.theme.clone();
    let groups = groups(cx);
    let sides: Vec<Side> = groups.iter().flat_map(|group| group.sides.iter().cloned()).collect();
    if sides.len() < 2 {
        sheet.text(ALONE, theme.muted);
        return;
    }
    sheet.text(ABOUT, theme.muted);
    let Some(page) = &view.settings else { return };
    let asks = uplink::uplink(cx).map(|uplink| uplink.read(cx).asks(cx)).unwrap_or_default();
    let (char, height) = (sheet.grid.char, sheet.grid.line + 6.0);
    let (cell, size) = (char * 4.0, (sheet.grid.line * 0.9).round());
    let id = |row: usize| SharedString::from(format!("shared-{row}"));
    let column = page.shared.column.min(sides.len() - 1);
    let selected = (0..sides.len()).find(|row| sheet.selected.as_ref() == Some(&id(*row))).map(|row| (row, column));
    let lit = page.shared.over.filter(|(row, column)| *row < sides.len() && *column < sides.len()).or(selected);
    let line = || div().flex().flex_none().items_center().h(px(height));
    let lane = |lit: bool| line().w(px(cell)).when(lit, |this| this.bg(theme.selection));

    let mut names = div().flex().flex_col().flex_none().w(px(char * 27.0)).child(line());
    let numbers = (0..sides.len()).map(|column| {
        let on = lit.is_some_and(|lit| lit.1 == column);
        lane(on).justify_center().text_color(if on { theme.text } else { theme.faint }).child((column + 1).to_string())
    });
    let mut marks = div().flex().flex_col().child(line().children(numbers));
    let mut row = 0;
    for group in &groups {
        names = names.child(
            line()
                .text_color(theme.muted)
                .child(div().flex_none().w(px(char * 5.0)).flex().justify_end().pr(px(char)).child(group.glyph))
                .child(div().min_w_0().truncate().child(group.title.clone()))
                .child(div().flex_none().pl(px(char)).text_color(theme.faint).child(group.state.clone())),
        );
        marks = marks.child(
            line().children((0..sides.len()).map(|column| lane(row > 0 && lit.is_some_and(|lit| lit.1 == column)))),
        );
        for side in &group.sides {
            let on = lit.is_some_and(|lit| lit.0 == row);
            let chosen = selected.is_some_and(|selected| selected.0 == row);
            names = names.child(
                line()
                    .relative()
                    .text_color(if group.online { theme.text } else { theme.faint })
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .justify_end()
                            .w(px(char * 3.0))
                            .text_color(if on { theme.text } else { theme.faint })
                            .child((row + 1).to_string()),
                    )
                    .child(div().min_w_0().truncate().pl(px(char * 2.0)).child(side.name.clone()))
                    .when(chosen, |this| this.child(revealer(sheet))),
            );
            let cells = sides.iter().enumerate().map(|(column, other)| {
                let bond = bond(side, other, &asks, cx);
                let (own, dead) = (side.end.computer.is_none(), matches!(bond, Bond::Same));
                let dim = !(side.online && other.online);
                let (a, b) = (side.clone(), other.clone());
                lane(on || lit.is_some_and(|lit| lit.1 == column))
                    .id(SharedString::from(format!("shared-{row}-{column}")))
                    .justify_center()
                    .child(face(&bond, own, size, &theme).when(dim, |this| this.opacity(0.4)))
                    .when(!dead, |this| {
                        this.on_hover(cx.listener(move |view, over: &bool, _, cx| {
                            let was = view.settings.as_ref().and_then(|page| page.shared.over);
                            match over {
                                true => point(view, Some((row, column)), cx),
                                false if was == Some((row, column)) => point(view, None, cx),
                                false => {}
                            }
                        }))
                        .when(!sheet.locked, |this| {
                            this.on_click(cx.listener(move |_, _, _, cx| {
                                let (a, b) = (a.clone(), b.clone());
                                cx.defer(move |cx| press(a, b, cx));
                                cx.notify();
                            }))
                        })
                    })
            });
            marks = marks.child(line().children(cells));
            let (last, all) = (sides.len() - 1, sides.clone());
            sheet.lines.push(Line {
                id: id(row),
                act: act(move |press, view, _, cx| {
                    let Some(page) = &mut view.settings else { return };
                    let column = page.shared.column.min(last);
                    match press {
                        Press::Less => page.shared.column = column.saturating_sub(1),
                        Press::More => page.shared.column = (column + 1).min(last),
                        Press::Open | Press::Toggle => {
                            let (a, b) = (all[row].clone(), all[column].clone());
                            cx.defer(move |cx| self::press(a, b, cx));
                        }
                    }
                    page.shared.over = None;
                    cx.notify();
                })
                .filter(|_| !sheet.locked),
                reset: None,
            });
            row += 1;
        }
    }
    let told = lit.filter(|(row, column)| row != column).map(|(row, column)| {
        let (a, b) = (&sides[row], &sides[column]);
        let (glyph, text, color) = words(&bond(a, b, &asks, cx), a, b, &theme);
        let name = |side: &Side| div().text_color(theme.text).child(side.place());
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(char))
                    .text_color(theme.muted)
                    .child(name(a))
                    .child("and")
                    .child(name(b)),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .text_color(color)
                    .when(!glyph.is_empty(), |this| this.child(div().flex_none().child(spinner::text(glyph))))
                    .child(div().min_w_0().child(text)),
            )
    });
    let width = char * 27.0 + cell * sides.len() as f32;
    let beside = sheet.grid.width - width >= char * 38.0;
    let side = div()
        .flex()
        .flex_col()
        .gap(px(sheet.grid.line * 0.8))
        .child(div().min_h(px(sheet.grid.line * 3.0)).children(told))
        .child(legend(&theme));
    let marks = div().id("shared-marks").min_w_0().overflow_x_scroll().child(marks);
    let table = div().flex().min_w_0().child(names).child(marks);
    let body: AnyElement = match beside {
        true => div()
            .flex()
            .gap(px(char * 4.0))
            .child(table)
            .child(side.flex_1().min_w_0().pt(px(height * 2.0)))
            .into_any_element(),
        false => {
            div().flex().flex_col().gap(px(sheet.grid.line)).child(table).child(side.pl(px(12.0))).into_any_element()
        }
    };
    sheet.place("shared-table", body);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_table_by_its_words() {
        assert!(is_meant("shared workspaces") && is_meant("connect") && !is_meant("font") && !is_meant(""));
    }
}
