use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Styled, Subscription, Window, div, px,
};

use crate::settings::{self, NucleusSettings};
use crate::settings_view::{Scope, group, origin, scoped_row};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Theme;
use crate::window::WorkspaceView;

pub struct Inputs {
    scope: Option<String>,
    prompt: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

fn current(scope: Option<&str>, cx: &App) -> NucleusSettings {
    scope.map(|id| settings::of(cx, id)).unwrap_or_else(|| settings::get(cx)).nucleus.clone()
}

pub fn sync(view: &mut WorkspaceView, scope: Option<String>, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let current = current(scope.as_deref(), cx);
    let Some(page) = &view.settings else { return };
    if page
        .nucleus
        .as_ref()
        .is_some_and(|inputs| inputs.scope == scope && inputs.prompt.read(cx).text == current.prompt)
    {
        return;
    }
    let prompt = cx.new(|cx| {
        let mut input = TextInput::new("Anything the Nucleus should know or always do", cx).multiline();
        input.set_text(&current.prompt, cx);
        input
    });
    let workspace = scope.clone();
    let subscription = cx.subscribe_in(&prompt, window, move |view, input, event, window, cx| match event {
        InputEvent::Changed => {
            let text = input.read(cx).text.clone();
            settings::update_in(workspace.as_deref(), cx, |settings| settings.nucleus.prompt = text);
        }
        InputEvent::Submit => input.update(cx, |input, cx| {
            let at = input.cursor_offset();
            input.splice(at..at, "\n", cx);
        }),
        InputEvent::Cancel => view.focus_current(window, cx),
        _ => {}
    });
    if let Some(page) = &mut view.settings {
        page.nucleus = Some(Inputs { scope, prompt, _subscriptions: vec![subscription] });
    }
}

pub fn render(view: &WorkspaceView, scope: &Scope, theme: &Theme) -> Vec<AnyElement> {
    let Some(inputs) = view.settings.as_ref().and_then(|page| page.nucleus.as_ref()) else { return Vec::new() };
    let global = scope.global.nucleus.prompt.trim();
    let global = match global.lines().count() {
        0 => "empty".to_string(),
        1 => "1 line".to_string(),
        lines => format!("{lines} lines"),
    };
    vec![
        group(theme)
            .child(scoped_row(
                "Your instructions",
                "Added under its own heading after what Nucli tells the Nucleus. A running Nucleus reads them at its next start; Nucleus: Restart applies them now and keeps the conversation",
                origin(scope, &["nucleus", "prompt"], global, theme),
                div(),
                theme,
            ))
            .child(
                div().px(px(12.0)).pb(px(10.0)).child(
                    div()
                        .min_h(px(120.0))
                        .px(px(6.0))
                        .py(px(4.0))
                        .bg(theme.background)
                        .border_1()
                        .border_color(theme.border)
                        .child(inputs.prompt.clone()),
                ),
            )
            .into_any_element(),
    ]
}
