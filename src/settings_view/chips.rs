use gpui::{Context, ParentElement, StatefulInteractiveElement, Styled, div};

use super::frame_row;
use super::row::{Press, Row, Sheet, act, switch};
use crate::settings_list::Setting;
use crate::statusbar::Chip;
use crate::window::WorkspaceView;

pub fn chips(sheet: &mut Sheet, cx: &Context<WorkspaceView>) {
    let theme = sheet.theme.clone();
    for group in ["Agent", "Terminal", "File view"] {
        let chips: Vec<Chip> = Chip::ALL
            .into_iter()
            .filter(|chip| chip.group() == group)
            .filter(|chip| sheet.wants(&format!("{} {} hidden chips", chip.title(), chip.hint())))
            .filter(|chip| !sheet.changed_only || chip.shown(cx) != (*chip != Chip::Usage))
            .collect();
        if !chips.is_empty() && !sheet.searching {
            sheet.heading(format!("{group} chips"), Vec::new());
        }
        for chip in chips {
            let on = chip.shown(cx);
            let changed = on != (chip != Chip::Usage);
            let control = switch(format!("chip-{}", chip.id()), on, changed, sheet.grid, &theme)
                .on_click(move |_, window, cx| chip.toggle(window, cx));
            let mut row =
                Row::new(chip.id(), chip.title(), control).note(chip.hint()).act(act(move |press, _, window, cx| {
                    let wanted = match press {
                        Press::Less => false,
                        Press::More => true,
                        _ => !chip.shown(cx),
                    };
                    if wanted != chip.shown(cx) {
                        chip.toggle(window, cx);
                    }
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
}

pub fn order(sheet: &mut Sheet, setting: &'static Setting, cx: &Context<WorkspaceView>) {
    let own = setting.changed(None, cx);
    let theme = &sheet.theme;
    let control = div().text_color(if own { theme.accent } else { theme.muted }).child(if own {
        "Your order"
    } else {
        "Default order"
    });
    if !sheet.searching {
        sheet.heading("Order", Vec::new());
    }
    let row = Row::new(setting.key, setting.name, control).note("Drag a chip in the bar to move it");
    let row = frame_row(setting, row, sheet, cx).act(None);
    sheet.push(row, cx);
}
