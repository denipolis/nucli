use gpui::{
    AnyElement, Context, FontStyle, FontWeight, HighlightStyle, InteractiveText, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, StrikethroughStyle, Styled, StyledText, UnderlineStyle, div, px,
};

use crate::ideas::{Actor, Entry, Idea};
use crate::terminal::links::{self, Target};
use crate::window::WorkspaceView;
use crate::{icons, note_ui, ui};

pub(crate) fn entry(
    view: &WorkspaceView,
    idea: &Idea,
    entry: &Entry,
    label: String,
    cx: &Context<WorkspaceView>,
) -> AnyElement {
    let (text, _) = entry.event.content().unwrap_or_default();
    let tab = match &entry.by {
        Actor::Tab(tab) => Some(tab.as_str()),
        _ => idea.tab.as_deref(),
    };
    let summary = entry.event.summary();
    let prefix = label.strip_suffix(&summary).unwrap_or_default();
    render(view, format!("{}-{}-{}", idea.id, entry.at, label != summary), tab, &label, text, prefix, cx)
}

pub(super) fn idea(view: &WorkspaceView, idea: &Idea, cx: &Context<WorkspaceView>) -> AnyElement {
    let summary = idea.summary();
    render(view, idea.id.clone(), idea.tab.as_deref(), &summary, &idea.text, "", cx)
}

fn render(
    view: &WorkspaceView,
    id: String,
    tab: Option<&str>,
    summary: &str,
    text: &str,
    prefix: &str,
    cx: &Context<WorkspaceView>,
) -> AnyElement {
    let theme = ui::theme(cx);
    let expandable = nucli_core::ideas::long_content(text);
    let open = view.idea_details.contains(&id);
    let button = expandable.then(|| {
        let key = id.clone();
        note_ui::icon_action(
            format!("details-{id}"),
            if open { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT },
            if open { "Hide details" } else { "Show details" },
            &theme,
        )
        .self_start()
        .cursor_pointer()
        .on_click(cx.listener(move |view, _, _, cx| {
            cx.stop_propagation();
            if !view.idea_details.remove(&key) {
                view.idea_details.insert(key.clone());
            }
            cx.notify();
        }))
    });
    let body = || {
        use nucli_core::markdown::{Block, block};
        let first_is_text = matches!(text.lines().next().map(block), Some(Block::Text(_)));
        let attribution = (!prefix.is_empty() && !first_is_text)
            .then(|| inline(view, tab, format!("{id}-prefix"), prefix.trim_end(), cx));
        let rows = text.lines().enumerate().map(|(index, line)| {
            let key = format!("{id}-line-{index}");
            match block(line) {
                Block::Heading(line) => div().font_weight(FontWeight::BOLD).child(inline(view, tab, key, line, cx)),
                Block::Item(depth, mark, line) => div()
                    .pl(px(depth as f32 * 8.0))
                    .flex()
                    .gap(px(4.0))
                    .child(div().flex_none().child(mark.to_owned()))
                    .child(div().flex_1().min_w_0().child(inline(view, tab, key, line, cx))),
                Block::Quote(line) => {
                    div().pl(px(4.0)).border_l_1().border_color(theme.border).child(inline(view, tab, key, line, cx))
                }
                Block::Rule => div().h(px(1.0)).bg(theme.border),
                Block::Text(line) => {
                    let line = if index == 0 { format!("{prefix}{line}") } else { line.to_owned() };
                    div().child(inline(view, tab, key, &line, cx))
                }
            }
        });
        div().flex().flex_col().min_w_0().children(attribution).children(rows)
    };
    let content = if text.is_empty() || (expandable && !open) {
        div().line_clamp(3).child(inline(view, tab, format!("{id}-summary"), summary, cx))
    } else {
        body()
    };
    div()
        .flex()
        .items_start()
        .min_w_0()
        .gap(px(note_ui::GAP))
        .child(div().flex_1().min_w_0().child(content))
        .children(button)
        .into_any_element()
}

pub(crate) fn inline(
    view: &WorkspaceView,
    tab: Option<&str>,
    id: String,
    line: &str,
    cx: &Context<WorkspaceView>,
) -> AnyElement {
    let theme = ui::theme(cx);
    let (text, spans, mut targets) = nucli_core::markdown::marked(line);
    if text.is_empty() {
        return div().h(px(5.0)).into_any_element();
    }
    let plain = links::tokens(&text)
        .into_iter()
        .filter(|(range, token)| {
            links::might_be_target(token)
                && !targets.iter().any(|(other, _)| range.start < other.end && other.start < range.end)
        })
        .map(|(range, token)| (range, token.to_string()))
        .collect::<Vec<_>>();
    targets.extend(plain);
    let mut highlights: Vec<_> = spans
        .into_iter()
        .filter(|(range, _)| !targets.iter().any(|(other, _)| range.start < other.end && other.start < range.end))
        .map(|(range, mark)| {
            (
                range,
                HighlightStyle {
                    font_weight: mark.bold.then_some(FontWeight::BOLD),
                    font_style: mark.italic.then_some(FontStyle::Italic),
                    color: mark.code.then_some(theme.accent),
                    strikethrough: mark
                        .strike
                        .then_some(StrikethroughStyle { thickness: px(1.0), color: Some(theme.muted) }),
                    ..Default::default()
                },
            )
        })
        .collect();
    highlights.extend(targets.iter().map(|(range, _)| {
        (
            range.clone(),
            HighlightStyle {
                color: Some(theme.accent),
                underline: Some(UnderlineStyle { thickness: px(1.0), color: Some(theme.accent), wavy: false }),
                ..Default::default()
            },
        )
    }));
    highlights.sort_by_key(|(range, _)| range.start);
    let styled = StyledText::new(text).with_highlights(highlights);
    if targets.is_empty() {
        return styled.into_any_element();
    }
    let (ranges, targets): (Vec<_>, Vec<_>) = targets.into_iter().unzip();
    let session = tab.and_then(|tab| view.store(cx).session(tab)).map(|session| session.read(cx));
    let project = session
        .map(|session| session.project.clone())
        .or_else(|| {
            view.state(cx).and_then(|state| {
                state
                    .current_project()
                    .filter(|project| !project.is_scratch())
                    .or_else(|| (state.projects.len() == 1).then(|| &state.projects[0]))
                    .map(|project| project.path.clone())
            })
        })
        .unwrap_or_default();
    let cwd = session.map(|session| session.working_dir().to_path_buf()).unwrap_or_else(|| project.clone());
    let remote = view.state(cx).is_some_and(|state| state.host.is_some());
    let weak = cx.entity().downgrade();
    InteractiveText::new(SharedString::from(id), styled)
        .on_click(ranges, move |index, window, cx| {
            let Some(token) = targets.get(index) else { return };
            cx.stop_propagation();
            if token.starts_with("http://") || token.starts_with("https://") {
                cx.open_url(token);
                return;
            }
            let path = nucli_core::markdown::file_link(token).map(|(path, line)| Target::File(path.into(), line));
            if path.is_none() && project.as_os_str().is_empty() && cwd.as_os_str().is_empty() {
                return;
            }
            let _ = weak.update(cx, |view, cx| {
                if let Some(Target::File(path, line)) = path {
                    view.open_path(&path, line, window, cx);
                } else if remote && token.starts_with("~/") {
                    let (path, line) = links::split_position(token);
                    view.open_path(std::path::Path::new(path), line, window, cx);
                } else if remote {
                    if let Some(Target::File(path, line)) = links::find(token, &cwd, &project, &|_| true) {
                        view.open_path(&path, line, window, cx);
                    }
                } else {
                    let (token, cwd, project) = (token.clone(), cwd.clone(), project.clone());
                    cx.spawn_in(window, async move |view, cx| {
                        let target = cx
                            .background_executor()
                            .spawn(async move { links::classify(&token, &cwd, &project) })
                            .await;
                        if let Some(Target::File(path, line)) = target {
                            let _ = view.update_in(cx, |view, window, cx| view.open_path(&path, line, window, cx));
                        }
                    })
                    .detach();
                }
            });
        })
        .into_any_element()
}
