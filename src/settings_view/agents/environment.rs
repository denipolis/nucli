use gpui::prelude::FluentBuilder;
use gpui::{
    App, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, px,
};
use serde_json::Value;

use super::{Slot, Variables};
use crate::agents::{AgentProfile, is_secret, is_variable};
use crate::settings_view::row::{self, Line, Press, Sheet, act, icon};
use crate::settings_view::{Blank, edit_field, field, offer_undo};
use crate::window::WorkspaceView;
use crate::{agent_list, icons};

fn split(text: &str) -> (String, Option<String>) {
    let text = text.trim();
    let text = text.strip_prefix("export ").unwrap_or(text).trim_start();
    let Some((name, value)) = text.split_once('=') else { return (text.into(), None) };
    let value = value.trim();
    let bare =
        ['"', '\''].into_iter().find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote)).unwrap_or(value);
    (name.trim().into(), Some(bare.into()))
}

fn name_error(name: &str, own: &str, agent: &AgentProfile) -> Option<&'static str> {
    if name.is_empty() {
        None
    } else if !is_variable(name) {
        Some("Letters, digits and _ only")
    } else if name != own && agent.env.contains_key(name) {
        Some("Already in the list")
    } else {
        None
    }
}

fn rename(variables: &mut Variables, from: &str, to: &str, value: Option<String>) -> bool {
    if !is_variable(to) || from != to && variables.contains_key(to) {
        return false;
    }
    let old = variables.shift_remove(from);
    let value = value.map(Value::from).or(old).unwrap_or_else(|| "".into());
    variables.insert(to.into(), value);
    true
}

fn remove(view: &mut WorkspaceView, agent: &Slot, variable: &Slot, cx: &mut Context<WorkspaceView>) {
    if let Some(page) = &mut view.settings {
        page.agents.adding = None;
        page.selected = None;
    }
    let name = variable.name();
    let mut old = None;
    agent_list::change_variables(&agent.name(), |variables| old = variables.shift_remove(&name), cx);
    let Some(value) = old else { return };
    let agent = agent.clone();
    let undo = {
        let name = name.clone();
        move |cx: &mut App| {
            let put = |variables: &mut Variables| _ = variables.entry(name.clone()).or_insert(value.clone());
            agent_list::change_variables(&agent.name(), put, cx);
        }
    };
    offer_undo(view, format!("Removed {name}"), undo, cx);
}

pub fn rows(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    agent: &AgentProfile,
    owner: &Slot,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let theme = sheet.theme.clone();
    let add = icon("variable-add", icons::ADD, "Add a variable", &theme).on_click(cx.listener({
        let owner = owner.id;
        move |view, _, _, cx| {
            if let Some(page) = &mut view.settings {
                let slot = page.agents.new_slot(owner, "");
                page.fresh = Some(slot.field("name"));
                page.agents.draft.borrow_mut().clear();
                page.agents.adding = Some(slot);
            }
            cx.notify();
        }
    }));
    sheet.heading("Environment", vec![add.into_any_element()]);
    let Some(page) = &mut view.settings else { return };
    let state = &mut page.agents;
    if state.adding.as_ref().is_some_and(|slot| !slot.name().is_empty()) {
        state.adding = None;
    }
    let mut slots: Vec<Slot> = agent.env.keys().map(|name| state.slot(owner.id, name)).collect();
    slots.extend(state.adding.clone());
    if slots.is_empty() {
        sheet.text("No variables. They are set only for this agent", theme.faint);
    }
    for slot in slots {
        variable(view, sheet, agent, owner, &slot, window, cx);
    }
}

fn variable(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    agent: &AgentProfile,
    owner: &Slot,
    slot: &Slot,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let theme = sheet.theme.clone();
    let grid = sheet.grid;
    let Some(state) = view.settings.as_ref().map(|page| &page.agents) else { return };
    let (draft, revealed) = (state.draft.clone(), state.revealed.contains(&slot.id));
    let name = slot.name();
    let value = agent.env.get(&name).cloned().unwrap_or_else(|| draft.borrow().clone());
    let row = SharedString::from(format!("agents.env.{}", slot.id));
    let selected = sheet.selected.as_ref() == Some(&row);
    let (name_id, value_id) = (slot.field("name"), slot.field("value"));
    let blank = Blank { row: &row, id: name_id.clone(), text: name.clone(), placeholder: "NAME", multiline: false };
    let save = {
        let (owner, slot, draft) = (owner.clone(), slot.clone(), draft.clone());
        move |text: String, cx: &mut App| {
            let from = slot.name();
            let (to, typed) = split(&text);
            let typed = typed.or_else(|| Some(draft.take()).filter(|draft| from.is_empty() && !draft.is_empty()));
            let mut renamed = false;
            agent_list::change_variables(&owner.name(), |variables| renamed = rename(variables, &from, &to, typed), cx);
            if renamed {
                *slot.name.borrow_mut() = to;
            }
        }
    };
    let name_input = field(view, sheet, blank, save, window, cx);
    let typed = name_input.as_ref().map(|input| split(&input.read(cx).text).0).unwrap_or_default();
    let error = name_error(&typed, &name, agent);
    let secret = is_secret(&typed, &value);
    let blank = Blank { row: &row, id: value_id.clone(), text: value.clone(), placeholder: "Value", multiline: false };
    let save = {
        let (owner, slot) = (owner.clone(), slot.clone());
        move |text: String, cx: &mut App| {
            let name = slot.name();
            if name.is_empty() {
                *draft.borrow_mut() = text;
                return;
            }
            let put = |variables: &mut Variables| _ = variables.insert(name, text.into());
            agent_list::change_variables(&owner.name(), put, cx);
        }
    };
    let value_input = field(view, sheet, blank, save, window, cx);
    if let Some(input) = &value_input {
        input.update(cx, |input, _| input.masked = secret && !revealed);
    }
    let width = grid.char * 22.0;
    let line = div()
        .id(row.clone())
        .relative()
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(grid.row() + 2.0))
        .pl(px(12.0))
        .pr(px(4.0))
        .when(selected, |this| this.bg(theme.selection).child(row::revealer(sheet)))
        .children(name_input.map(|input| {
            row::frame(width, &theme)
                .flex_shrink(1.0)
                .min_w_0()
                .when(error.is_some(), |this| this.border_color(theme.red))
                .child(input)
        }))
        .children(value_input.map(|input| row::frame(width, &theme).flex_1().min_w_0().child(input)))
        .when(secret, |this| {
            let (glyph, tip) =
                if revealed { (icons::EYE_CLOSED, "Hide the value") } else { (icons::EYE, "Show the value") };
            let id = slot.id;
            this.child(icon("variable-eye", glyph, tip, &theme).on_click(cx.listener(move |view, _, _, cx| {
                if let Some(page) = &mut view.settings
                    && !page.agents.revealed.remove(&id)
                {
                    page.agents.revealed.insert(id);
                }
                cx.notify();
            })))
        })
        .child(icon("variable-remove", icons::CLOSE, "Remove", &theme).on_click(cx.listener({
            let (owner, slot) = (owner.clone(), slot.clone());
            move |view, _, _, cx| remove(view, &owner, &slot, cx)
        })));
    sheet.place(
        row.clone(),
        div()
            .child(line)
            .children(error.map(|error| div().pl(px(12.0)).pb(px(4.0)).text_color(theme.red).child(error)))
            .into_any_element(),
    );
    sheet.lines.push(Line {
        id: row,
        act: act(move |press, view, window, cx| {
            if press == Press::Open {
                edit_field(view, None, &value_id, window, cx);
            }
        }),
        reset: None,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_pasted_assignments() {
        assert_eq!(split("NAME"), ("NAME".into(), None));
        assert_eq!(split("NAME=a=b"), ("NAME".into(), Some("a=b".into())));
        assert_eq!(split(" export NAME=\"a b\" "), ("NAME".into(), Some("a b".into())));
        assert_eq!(split("NAME='"), ("NAME".into(), Some("'".into())));
    }

    #[test]
    fn a_rename_never_drops_a_value() {
        let mut variables = Variables::new();
        assert!(rename(&mut variables, "", "A", None));
        assert!(rename(&mut variables, "A", "B", Some("1".into())));
        assert!(rename(&mut variables, "", "C", Some("2".into())));
        assert!(!rename(&mut variables, "B", "C", None));
        assert!(!rename(&mut variables, "B", "not a name", None));
        assert!(!rename(&mut variables, "B", "", None));
        assert!(rename(&mut variables, "B", "D", None));
        assert_eq!(Value::Object(variables), serde_json::json!({"C": "2", "D": "1"}));
    }
}
