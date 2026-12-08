use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};

use crate::agents::AgentProfile;
use crate::icons;
use crate::settings::{self, Feature, NucleusSettings, Settings};
use crate::settings_view::{Scope, auto_ping_row, group, on_off, origin, scoped_row};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Theme;
use crate::window::WorkspaceView;

type Write = Box<dyn Fn(&mut Settings, String)>;

pub struct Inputs {
    scope: Option<String>,
    prompt: Entity<TextInput>,
    model: Entity<TextInput>,
    models: Vec<(String, Entity<TextInput>)>,
    _subscriptions: Vec<Subscription>,
}

fn current(scope: Option<&str>, cx: &App) -> NucleusSettings {
    scope.map(|id| settings::of(cx, id)).unwrap_or_else(|| settings::get(cx)).nucleus.clone()
}

fn launchable(settings: &Settings) -> Vec<AgentProfile> {
    settings.agents.iter().filter(|profile| profile.is_launchable()).cloned().collect()
}

fn takes_model(profile: &AgentProfile) -> bool {
    profile.kind().and_then(|kind| kind.model_flag()).is_some()
}

fn parse(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|model| !model.is_empty()).map(String::from).collect()
}

fn fresh(inputs: &Inputs, scope: &Option<String>, current: &NucleusSettings, names: &[String], cx: &App) -> bool {
    inputs.scope == *scope
        && inputs.prompt.read(cx).text == current.prompt
        && inputs.model.read(cx).text == current.model
        && inputs.models.iter().map(|(name, _)| name).eq(names.iter())
        && inputs
            .models
            .iter()
            .all(|(name, input)| parse(&input.read(cx).text) == current.models.get(name).cloned().unwrap_or_default())
}

pub fn sync(view: &mut WorkspaceView, scope: Option<String>, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let current = current(scope.as_deref(), cx);
    let names: Vec<String> =
        launchable(settings::get(cx)).into_iter().filter(takes_model).map(|profile| profile.name).collect();
    let Some(page) = &view.settings else { return };
    if page.nucleus.as_ref().is_some_and(|inputs| fresh(inputs, &scope, &current, &names, cx)) {
        return;
    }
    let mut subscriptions = Vec::new();
    let mut field = |text: &str, placeholder: &str, multiline: bool, write: Write| {
        let input = cx.new(|cx| {
            let input = TextInput::new(placeholder, cx);
            let mut input = if multiline { input.multiline() } else { input };
            input.set_text(text, cx);
            input
        });
        let workspace = scope.clone();
        subscriptions.push(cx.subscribe_in(&input, window, move |view, input, event, window, cx| match event {
            InputEvent::Changed => {
                let text = input.read(cx).text.clone();
                settings::update_in(workspace.as_deref(), cx, |settings| write(settings, text));
            }
            InputEvent::Submit if multiline => input.update(cx, |input, cx| {
                let at = input.cursor_offset();
                input.splice(at..at, "\n", cx);
            }),
            InputEvent::Submit | InputEvent::Cancel => view.focus_current(window, cx),
            _ => {}
        }));
        input
    };
    let prompt = field(
        &current.prompt,
        "Anything the Nucleus should know or always do",
        true,
        Box::new(|settings, text| settings.nucleus.prompt = text),
    );
    let model =
        field(&current.model, "the CLI's choice", false, Box::new(|settings, text| settings.nucleus.model = text));
    let models = names
        .iter()
        .map(|name| {
            let text = current.models.get(name).map(|models| models.join(", ")).unwrap_or_default();
            let key = name.clone();
            let write = Box::new(move |settings: &mut Settings, text: String| match parse(&text) {
                models if models.is_empty() => _ = settings.nucleus.models.remove(&key),
                models => _ = settings.nucleus.models.insert(key.clone(), models),
            });
            (name.clone(), field(&text, "any", false, write))
        })
        .collect();
    if let Some(page) = &mut view.settings {
        page.nucleus = Some(Inputs { scope, prompt, model, models, _subscriptions: subscriptions });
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
        heading("Agents and models", theme),
        group(theme).children(agent_rows(scope, theme)).child(default_row(scope, theme)).into_any_element(),
        group(theme).children(model_rows(inputs, scope, theme)).into_any_element(),
        heading("What it does", theme),
        group(theme)
            .children(Feature::ALL.into_iter().map(|feature| switch(feature, scope, theme)))
            .child(auto_ping_row(scope, theme))
            .into_any_element(),
    ]
}

fn heading(text: &'static str, theme: &Theme) -> AnyElement {
    div().pt(px(4.0)).text_color(theme.muted).child(text).into_any_element()
}

fn text(feature: Feature) -> (&'static str, &'static str) {
    match feature {
        Feature::AnswerQuestions => (
            "Answer routine questions",
            "Decide an agent's routine questions itself (approach, commits, one-time permissions) instead of asking you",
        ),
        Feature::DecideUnanswered => (
            "Decide when you do not answer",
            "When an agent's question waits on you for 2 minutes, Nucli tells the Nucleus to pick the safest option",
        ),
        Feature::OpenProjects => ("Add projects", "Add a folder as a project (nucli open) when a task needs one"),
        Feature::Worktrees => ("Worktrees", "Give agents that work in one repository at the same time a worktree each"),
        Feature::Land => (
            "Land branches",
            "Rebase a worktree agent's branch onto the project's branch and fast-forward it, never push",
        ),
        Feature::Reviews => ("Ask for reviews", "Show a review card with the changes when work is ready"),
        Feature::CloseFinished => ("Close finished agents", "Close an agent's tab once its work is done and reported"),
        Feature::Plan => ("Plan notes", "Keep the plan and a note per piece of work beside the chat"),
        Feature::TaskNotes => ("Task notes", "Add a note with the live status of every agent it starts"),
        Feature::VerifyChecks => {
            ("Verify your checks", "Check an item you tick in a note before it counts; off, a tick counts at once")
        }
    }
}

fn switch(feature: Feature, scope: &Scope, theme: &Theme) -> Div {
    let (label, hint) = text(feature);
    let on = scope.current.nucleus.on(feature);
    let workspace = scope.workspace.clone();
    let checkbox = div()
        .id(SharedString::from(format!("nucleus-{}", feature.key())))
        .text_color(if on { theme.accent } else { theme.muted })
        .hover(|style| style.text_color(theme.text))
        .child(icons::checkbox(on))
        .on_click(move |_, _, cx| {
            settings::update_in(workspace.as_deref(), cx, |settings| {
                settings.nucleus.features.insert(feature, !on);
            })
        });
    let global = on_off(scope.global.nucleus.on(feature));
    scoped_row(label, hint, origin(scope, &["nucleus", "features", feature.key()], global, theme), checkbox, theme)
}

fn agent_rows(scope: &Scope, theme: &Theme) -> Vec<Div> {
    let all: Vec<String> = launchable(&scope.global).into_iter().map(|profile| profile.name).collect();
    let global = match &scope.global.nucleus.agents {
        None => "all".to_string(),
        Some(names) if names.is_empty() => "none".to_string(),
        Some(names) => names.join(", "),
    };
    let allowed = scope.current.nucleus.agents.clone().unwrap_or_else(|| all.clone());
    let header = scoped_row(
        "Agents it may start",
        "Profiles from Agents that nucli new may start for the Nucleus; it refuses the others",
        origin(scope, &["nucleus", "agents"], global, theme),
        div(),
        theme,
    );
    let rows = launchable(&scope.global).into_iter().map(|profile| {
        let on = allowed.contains(&profile.name);
        let (all, allowed, name, workspace) =
            (all.clone(), allowed.clone(), profile.name.clone(), scope.workspace.clone());
        let checkbox = div()
            .id(SharedString::from(format!("nucleus-agent-{}", profile.name)))
            .text_color(if on { theme.accent } else { theme.muted })
            .hover(|style| style.text_color(theme.text))
            .child(icons::checkbox(on))
            .on_click(move |_, _, cx| {
                let keep: Vec<String> =
                    all.iter().filter(|known| (**known == name) != allowed.contains(known)).cloned().collect();
                let list = (keep.len() < all.len()).then_some(keep);
                settings::update_in(workspace.as_deref(), cx, |settings| settings.nucleus.agents = list);
            });
        scoped_row(profile.name.clone(), profile.summary(), None, checkbox, theme)
    });
    std::iter::once(header).chain(rows).collect()
}

fn default_row(scope: &Scope, theme: &Theme) -> Div {
    let all: Vec<String> = launchable(&scope.global).into_iter().map(|profile| profile.name).collect();
    let allowed: Vec<String> = match &scope.current.nucleus.agents {
        Some(names) => all.into_iter().filter(|name| names.contains(name)).collect(),
        None => all,
    };
    let current = scope.current.nucleus.default_agent.clone();
    let global = scope.global.nucleus.default_agent.clone().unwrap_or_else(|| "its own".into());
    let choices = std::iter::once(None).chain(allowed.into_iter().map(Some)).map(|choice| {
        let active = choice == current;
        let workspace = scope.workspace.clone();
        let label = choice.clone().unwrap_or_else(|| "its own".into());
        div()
            .id(SharedString::from(format!("nucleus-default-{label}")))
            .px(px(6.0))
            .when(active, |this| this.bg(theme.accent).text_color(theme.on_accent))
            .when(!active, |this| this.text_color(theme.muted).hover(|style| style.text_color(theme.text)))
            .child(label)
            .on_click(move |_, _, cx| {
                let choice = choice.clone();
                settings::update_in(workspace.as_deref(), cx, |settings| settings.nucleus.default_agent = choice);
            })
    });
    scoped_row(
        "Default agent",
        "Started when the Nucleus names no agent; its own is the profile the Nucleus runs on",
        origin(scope, &["nucleus", "default_agent"], global, theme),
        div().flex().flex_wrap().justify_end().gap(px(4.0)).max_w(px(360.0)).children(choices),
        theme,
    )
}

fn boxed(input: &Entity<TextInput>, theme: &Theme) -> Div {
    div().w(px(220.0)).px(px(6.0)).bg(theme.background).border_1().border_color(theme.border).child(input.clone())
}

fn model_rows(inputs: &Inputs, scope: &Scope, theme: &Theme) -> Vec<Div> {
    let own = scoped_row(
        "Nucleus model",
        "The model of the Nucleus itself, passed to its CLI with --model at its next start",
        origin(
            scope,
            &["nucleus", "model"],
            Some(scope.global.nucleus.model.trim().to_string())
                .filter(|model| !model.is_empty())
                .unwrap_or_else(|| "the CLI's choice".into()),
            theme,
        ),
        boxed(&inputs.model, theme),
        theme,
    );
    let rows = inputs.models.iter().map(|(name, input)| {
        let global =
            scope.global.nucleus.models.get(name).map(|models| models.join(", ")).unwrap_or_else(|| "any".into());
        scoped_row(
            format!("Models for {name}"),
            "Comma separated; the first is the one it starts with",
            origin(scope, &["nucleus", "models", name], global, theme),
            boxed(input, theme),
            theme,
        )
    });
    std::iter::once(own).chain(rows).collect()
}
