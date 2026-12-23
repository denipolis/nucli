use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};

use super::row::{Line, Press, Row, Sheet, act, icon, revealer, switch};
use super::{frame_row, offer_undo};
use crate::icons;
use crate::motion::{self, Appear};
use crate::settings::{self, StatusChips};
use crate::settings_list::Setting;
use crate::sidebar::DragPreview;
use crate::statusbar::{self, BARS, Chip, DraggedChip};
use crate::ui;
use crate::window::WorkspaceView;

fn by_default(chip: Chip) -> bool {
    chip != Chip::Usage
}

fn place(chip: Chip, shown: bool, window: &mut gpui::Window, cx: &mut App) {
    if chip.shown(cx) != shown {
        chip.toggle(window, cx);
    }
}

pub fn board(sheet: &mut Sheet, cx: &Context<WorkspaceView>) {
    sheet.text("Click a chip to hide or show it, drag it to move it", sheet.theme.faint);
    for bar in BARS {
        let order: Vec<Chip> = Chip::ordered(cx).into_iter().filter(|chip| chip.bar() == bar).collect();
        let default = Chip::ALL.into_iter().filter(|chip| chip.bar() == bar);
        let changed =
            !default.eq(order.iter().copied()) || order.iter().any(|chip| chip.shown(cx) != by_default(*chip));
        let theme = sheet.theme.clone();
        let reset = changed.then(|| {
            icon(format!("reset-{bar}"), icons::DISCARD, "Back to the default chips and order", &theme)
                .on_click(cx.listener(move |view, _, _, cx| {
                    let before = settings::get(cx).clone();
                    Chip::reset_bar(bar, cx);
                    let undo = move |cx: &mut App| {
                        settings::update(cx, |settings| {
                            settings.chip_order.clone_from(&before.chip_order);
                            settings.hidden_chips.clone_from(&before.hidden_chips);
                            settings.usage_limits = before.usage_limits;
                        })
                    };
                    offer_undo(view, format!("{bar}: chips are back to the default"), undo, cx);
                }))
                .into_any_element()
        });
        sheet.heading(bar, reset.into_iter().collect());
        let (shown, hidden): (Vec<Chip>, Vec<Chip>) = order.into_iter().partition(|chip| chip.shown(cx));
        let boxes = [("Shown", shown, true), ("Hidden", hidden, false)]
            .map(|(label, chips, on)| tray(sheet, bar, label, chips, on, cx));
        let off = settings::get(cx).status_chips == StatusChips::Off;
        let selected = Chip::ALL
            .into_iter()
            .filter(|chip| chip.bar() == bar)
            .find(|chip| sheet.selected.as_ref().is_some_and(|id| id == chip.id()));
        let text = selected.map(|chip| format!("{}: {}", chip.title(), chip.about())).unwrap_or_default();
        sheet.body.push(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .pl(px(12.0))
                .py(px(4.0))
                .when(off, |this| this.opacity(0.6))
                .children(boxes)
                .child(div().min_h(px(sheet.grid.line)).text_color(theme.faint).child(text))
                .into_any_element(),
        );
    }
}

fn tray(
    sheet: &mut Sheet,
    bar: &'static str,
    label: &'static str,
    chips: Vec<Chip>,
    on: bool,
    cx: &Context<WorkspaceView>,
) -> AnyElement {
    let (theme, grid) = (sheet.theme.clone(), sheet.grid);
    let accent = theme.accent;
    let empty = chips.is_empty();
    let chips: Vec<_> = chips
        .into_iter()
        .enumerate()
        .map(|(at, chip)| {
            let id = SharedString::from(format!("chip-tile-{}-{on}-{at}", chip.id()));
            div().child(tile(sheet, chip, on, cx)).appear(id, motion::BASE, px(0.0))
        })
        .collect();
    div()
        .flex()
        .items_center()
        .child(div().flex_none().w(px(grid.char * 9.0)).text_color(theme.muted).child(label))
        .child(
            div()
                .id(SharedString::from(format!("{bar}-{label}")))
                .flex()
                .flex_1()
                .min_w_0()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .min_h(px(grid.row() + 8.0))
                .px(px(8.0))
                .py(px(5.0))
                .border_1()
                .border_color(theme.border)
                .when(on, |this| this.bg(theme.surface))
                .when(empty, |this| {
                    this.text_color(theme.faint).child(if on {
                        "Drop a chip here to show it"
                    } else {
                        "Nothing is hidden"
                    })
                })
                .children(chips)
                .can_drop(move |drag, _, _| drag.downcast_ref::<DraggedChip>().is_some_and(|drag| drag.0.bar() == bar))
                .drag_over::<DraggedChip>(move |style, _, _, _| style.border_color(accent))
                .on_drop(cx.listener(move |_, drag: &DraggedChip, window, cx| {
                    place(drag.0, on, window, cx);
                    if on {
                        drag.0.move_last(cx);
                    }
                    cx.notify();
                })),
        )
        .into_any_element()
}

fn tile(sheet: &mut Sheet, chip: Chip, on: bool, cx: &Context<WorkspaceView>) -> AnyElement {
    let theme = sheet.theme.clone();
    let id = SharedString::from(chip.id());
    let selected = sheet.selected.as_ref() == Some(&id);
    let accent = theme.accent;
    let press = act(move |press, _, window, cx| match press {
        Press::Open | Press::Toggle => chip.toggle(window, cx),
        Press::Less => chip.shift(false, cx),
        Press::More => chip.shift(true, cx),
    });
    let reset: Option<crate::menu::Run> = (on != by_default(chip)).then(|| {
        let run: crate::menu::Run = std::rc::Rc::new(move |_, window, cx| place(chip, by_default(chip), window, cx));
        run
    });
    sheet.lines.push(Line { id: id.clone(), act: press.filter(|_| !sheet.locked), reset });
    statusbar::sample(chip, &theme)
        .id(id)
        .relative()
        .when(!on, |this| this.border_dashed().bg(theme.background).text_color(theme.faint))
        .when(selected, |this| this.border_color(theme.accent).bg(theme.selection).child(revealer(sheet)))
        .hover(|style| style.bg(theme.hover).border_color(theme.muted))
        .tooltip(ui::tooltip(format!("{}: {}", chip.title(), chip.about())))
        .on_click(cx.listener(move |_, _, window, cx| {
            chip.toggle(window, cx);
            cx.notify();
        }))
        .on_drag(DraggedChip(chip), |drag: &DraggedChip, _, _, cx| cx.new(|_| DragPreview(drag.0.title().into())))
        .can_drop(move |drag, _, _| {
            on && drag.downcast_ref::<DraggedChip>().is_some_and(|drag| drag.0.bar() == chip.bar())
        })
        .drag_over::<DraggedChip>(move |style, _, _, _| style.border_color(accent))
        .when(on, |this| {
            this.on_drop(cx.listener(move |_, drag: &DraggedChip, window, cx| {
                place(drag.0, true, window, cx);
                drag.0.move_to(chip, cx);
                cx.notify();
            }))
        })
        .into_any_element()
}

pub fn chips(sheet: &mut Sheet, cx: &Context<WorkspaceView>) {
    let theme = sheet.theme.clone();
    let chips = Chip::ALL
        .into_iter()
        .filter(|chip| sheet.wants(&format!("{} {} hidden chips", chip.title(), chip.hint())))
        .filter(|chip| !sheet.changed_only || chip.shown(cx) != by_default(*chip))
        .collect::<Vec<_>>();
    for chip in chips {
        let on = chip.shown(cx);
        let changed = on != by_default(chip);
        let control = switch(format!("chip-{}", chip.id()), on, changed, sheet.grid, &theme)
            .on_click(move |_, window, cx| chip.toggle(window, cx));
        let mut row =
            Row::new(chip.id(), chip.title(), control).note(chip.hint()).act(act(move |press, _, window, cx| {
                let wanted = match press {
                    Press::Less => false,
                    Press::More => true,
                    _ => !chip.shown(cx),
                };
                place(chip, wanted, window, cx);
            }));
        if sheet.grid.notes && chip.hint().chars().count() > 45 {
            row = row.help(chip.hint());
        }
        if changed {
            let tip = if on { "Default: Off" } else { "Default: On" };
            row = row.changed(tip, move |_, window, cx| chip.toggle(window, cx));
        }
        sheet.push(row, cx);
    }
}

pub fn order(sheet: &mut Sheet, setting: &'static Setting, cx: &Context<WorkspaceView>) {
    let own = setting.changed(None, cx);
    let theme = &sheet.theme;
    let control = div().text_color(if own { theme.accent } else { theme.muted }).child(if own {
        "Your order"
    } else {
        "Default order"
    });
    let row = Row::new(setting.key, setting.name, control).note("Drag a chip on the page or in the bar");
    let row = frame_row(setting, row, sheet, cx).act(None);
    sheet.push(row, cx);
}
