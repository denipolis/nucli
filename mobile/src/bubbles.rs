use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Div, FontStyle, FontWeight, HighlightStyle, InteractiveElement, InteractiveText, IntoElement,
    ObjectFit, ParentElement, SharedString, StatefulInteractiveElement, StrikethroughStyle, Styled, StyledImage,
    StyledText, UnderlineStyle, Window, div, img, px,
};
use nucli_core::icons;
use nucli_core::markdown::{Block, block, image_label, image_tags, marked, quoted};
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::{ChatCall, ChatLink, ChatRole, ChatTaskKind};

use crate::chat::Shown;
use crate::ui;

pub type Open = Rc<dyn Fn(ChatLink, &mut Window, &mut App)>;
pub type Tap = Rc<dyn Fn(usize, &mut Window, &mut App)>;
pub type Pick = Rc<dyn Fn(String, &mut Window, &mut App)>;

const PICTURE: f32 = 220.0;
const TRIM: &[char] = &['`', '"', '\'', '(', ')', '[', ']', '<', '>', ',', ';', '!', '?', '*'];

pub fn label(link: &ChatLink) -> String {
    let Some(path) = &link.path else { return link.token.clone() };
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let suffix = link.token.rfind(name).map_or("", |at| &link.token[at + name.len()..]);
    let suffix = if suffix.starts_with(':') { suffix } else { "" };
    format!("{}{name}{suffix}", if link.token.starts_with('@') { "@" } else { "" })
}

fn tokens(line: &str, links: &HashMap<String, ChatLink>) -> Vec<(Range<usize>, ChatLink)> {
    let mut found = Vec::new();
    let mut at = 0;
    for word in line.split_whitespace() {
        let start = at + line[at..].find(word).unwrap_or(0);
        at = start + word.len();
        let trimmed = word
            .trim_start_matches(TRIM)
            .trim_end_matches(|character| TRIM.contains(&character) || ".:".contains(character));
        let offset = word.find(trimmed).unwrap_or(0);
        if let Some(link) = links.get(trimmed).or_else(|| links.get(word)) {
            let token = if links.contains_key(trimmed) { trimmed } else { word };
            let begin = start + if token == trimmed { offset } else { 0 };
            found.push((begin..begin + token.len(), link.clone()));
        }
    }
    found
}

fn images(line: &str) -> String {
    let mut shown = String::new();
    let mut at = 0;
    for (range, number) in image_tags(line) {
        shown.push_str(&line[at..range.start]);
        shown.push_str(&image_label(number));
        at = range.end;
    }
    shown.push_str(&line[at..]);
    shown
}

pub fn inline(
    id: SharedString,
    line: &str,
    links: &HashMap<String, ChatLink>,
    theme: &Theme,
    open: &Open,
) -> AnyElement {
    let line = &images(line);
    let found = tokens(line, links);
    let mut raw = String::new();
    let mut labels = Vec::new();
    let mut at = 0;
    for (range, link) in &found {
        raw.push_str(&line[at..range.start]);
        let shown = label(link);
        raw.push_str(&shown);
        labels.push((shown, link.clone()));
        at = range.end;
    }
    raw.push_str(&line[at..]);
    let (text, spans, urls) = marked(&raw);
    let mut targets: Vec<(Range<usize>, ChatLink)> = Vec::new();
    let mut from = 0;
    for (shown, link) in labels {
        if let Some(start) = text[from..].find(&shown).map(|offset| from + offset) {
            targets.push((start..start + shown.len(), link));
            from = start + shown.len();
        }
    }
    for (range, url) in urls {
        let link = match url.strip_prefix("file://") {
            Some(path) => {
                let (path, line) = path.split_once("#L").unwrap_or((path, ""));
                let line = line.split('-').next().and_then(|line| line.parse().ok());
                ChatLink { token: url.clone(), path: Some(path.to_string()), line, ..Default::default() }
            }
            None => ChatLink { token: url.clone(), url: Some(url.clone()), ..Default::default() },
        };
        targets.push((range, link));
    }
    targets.sort_by_key(|(range, _)| range.start);
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = spans
        .into_iter()
        .map(|(range, inline)| {
            let style = HighlightStyle {
                font_weight: inline.bold.then_some(FontWeight::BOLD),
                font_style: inline.italic.then_some(FontStyle::Italic),
                color: inline.code.then_some(theme.accent),
                strikethrough: inline
                    .strike
                    .then_some(StrikethroughStyle { thickness: px(1.0), color: Some(theme.muted) }),
                ..Default::default()
            };
            (range, style)
        })
        .collect();
    for (range, _) in &targets {
        let style = HighlightStyle {
            color: Some(theme.accent),
            underline: Some(UnderlineStyle { thickness: px(1.0), color: Some(theme.accent), wavy: false }),
            ..Default::default()
        };
        highlights.retain(|(other, _)| other.end <= range.start || other.start >= range.end);
        highlights.push((range.clone(), style));
    }
    highlights.sort_by_key(|(range, _)| range.start);
    let styled = StyledText::new(text).with_highlights(highlights);
    if targets.is_empty() {
        return styled.into_any_element();
    }
    let (ranges, links): (Vec<Range<usize>>, Vec<ChatLink>) = targets.into_iter().unzip();
    let open = open.clone();
    InteractiveText::new(id, styled)
        .on_click(ranges, move |index, window, cx| {
            if let Some(link) = links.get(index) {
                open(link.clone(), window, cx);
            }
        })
        .into_any_element()
}

pub fn markdown(id: &str, text: &str, links: &HashMap<String, ChatLink>, theme: &Theme, open: &Open) -> Div {
    let mut body = div().flex().flex_col().gap(px(2.0)).min_w_0();
    let mut code: Option<Vec<String>> = None;
    for (index, line) in text.lines().enumerate() {
        let id = SharedString::from(format!("{id}-{index}"));
        if line.trim_start().starts_with("```") {
            match code.take() {
                Some(lines) => body = body.child(code_block(lines, theme)),
                None => code = Some(Vec::new()),
            }
            continue;
        }
        if let Some(lines) = code.as_mut() {
            lines.push(line.to_string());
            continue;
        }
        if line.trim().is_empty() {
            body = body.child(div().h(px(6.0)));
            continue;
        }
        if line.trim_start().starts_with('|') {
            body = body.child(div().text_color(theme.muted).whitespace_nowrap().child(line.trim().to_string()));
            continue;
        }
        let row = match block(line) {
            Block::Heading(heading) => {
                div().font_weight(FontWeight::BOLD).child(inline(id, heading, links, theme, open))
            }
            Block::Item(depth, marker, item) => div()
                .flex()
                .gap(px(8.0))
                .pl(px(depth as f32 * 6.0))
                .child(div().flex_none().text_color(theme.faint).child(marker.to_string()))
                .child(div().flex_1().min_w_0().child(inline(id, item, links, theme, open))),
            Block::Quote(quote) => div()
                .pl(px(8.0))
                .border_l_2()
                .border_color(theme.accent.opacity(0.5))
                .text_color(theme.muted)
                .child(inline(id, quote, links, theme, open)),
            Block::Rule => div().py(px(4.0)).child(div().h(px(1.0)).bg(theme.border)),
            Block::Text(text) => div().child(inline(id, text, links, theme, open)),
        };
        body = body.child(row);
    }
    if let Some(lines) = code {
        body = body.child(code_block(lines, theme));
    }
    body
}

fn code_block(lines: Vec<String>, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .px(px(8.0))
        .py(px(6.0))
        .bg(theme.background)
        .border_1()
        .border_color(theme.border)
        .text_size(px(ui::SMALL))
        .children(lines.into_iter().map(|line| {
            let color = match line.chars().next() {
                Some('+') => theme.green,
                Some('-') => theme.red,
                _ => theme.text,
            };
            div().text_color(color).child(if line.is_empty() { " ".to_string() } else { line })
        }))
}

fn pictures(shown: &Shown) -> Option<Div> {
    (!shown.pictures.is_empty()).then(|| {
        div().flex().flex_wrap().gap(px(6.0)).children(shown.pictures.iter().map(|(image, width, height)| {
            let scale = (PICTURE / (*width).max(1) as f32).min(1.0);
            img(image.clone()).w(px(*width as f32 * scale)).h(px(*height as f32 * scale)).object_fit(ObjectFit::Contain)
        }))
    })
}

fn command(text: &str) -> Option<&str> {
    if text.starts_with('!') {
        return Some(text.trim_start_matches('!').trim_start());
    }
    let name = text.strip_prefix('/')?.split(char::is_whitespace).next()?;
    (!name.is_empty() && !name.contains('/')).then_some(text)
}

fn call_line(call: &ChatCall, live: bool, open: bool, look: &Look) -> Div {
    let (theme, time) = (look.theme, look.time);
    let detail = look.links.get(&call.detail).map_or_else(|| call.detail.clone(), label);
    let (dot, color) = if live {
        (ui::spinner(time), theme.accent)
    } else if call.failed {
        (icons::DOT, theme.red)
    } else {
        (icons::DOT, theme.green)
    };
    let count = if call.count > 1 { format!(" ×{}", call.count) } else { String::new() };
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .min_w_0()
        .child(div().flex_none().text_color(color).child(dot))
        .child(div().flex_none().font_weight(FontWeight::BOLD).child(call.name.clone()))
        .child(div().flex_1().min_w_0().truncate().text_color(theme.muted).child(if detail.is_empty() {
            count
        } else {
            format!("({detail}){count}")
        }))
        .when(call.added > 0, |this| {
            this.child(div().flex_none().text_color(theme.green).child(format!("+{}", call.added)))
        })
        .when(call.removed > 0, |this| {
            this.child(div().flex_none().text_color(theme.red).child(format!("-{}", call.removed)))
        })
        .when(!call.diff.is_empty() || call.result.is_some(), |this| {
            this.child(div().flex_none().text_color(theme.faint).child(if open {
                icons::CHEVRON_DOWN
            } else {
                icons::CHEVRON_RIGHT
            }))
        })
}

pub struct Look<'a> {
    pub theme: &'a Theme,
    pub links: &'a HashMap<String, ChatLink>,
    pub open: Open,
    pub expand: Tap,
    pub agent: Pick,
    pub expanded: &'a HashSet<usize>,
    pub working: bool,
    pub time: u128,
}

pub fn bubble(index: usize, shown: &Shown, last: bool, look: &Look) -> AnyElement {
    let theme = look.theme;
    let message = &shown.message;
    let id = format!("message-{index}");
    if let Some(task) = &message.task {
        let glyph = match task.kind {
            ChatTaskKind::Agent => icons::AGENT,
            ChatTaskKind::Monitor => icons::GAUGE,
            ChatTaskKind::Shell => icons::TERMINAL,
        };
        let status = task.status.clone().unwrap_or_else(|| "running".into());
        let row = div()
            .id(SharedString::from(id))
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(12.0))
            .text_color(theme.muted)
            .child(div().flex_none().child(glyph))
            .child(div().flex_1().min_w_0().truncate().child(task.label.clone()))
            .child(div().flex_none().text_size(px(ui::SMALL)).text_color(theme.faint).child(status));
        if task.kind == ChatTaskKind::Agent && !task.id.is_empty() {
            let (agent, id) = (look.agent.clone(), task.id.clone());
            return row
                .text_color(theme.accent)
                .child(div().flex_none().child(icons::CHEVRON_RIGHT))
                .on_click(move |_, window, cx| agent(id.clone(), window, cx))
                .into_any_element();
        }
        return row.into_any_element();
    }
    if let Some(call) = &message.call {
        let open = look.expanded.contains(&index);
        let live = last && look.working && call.result.is_none();
        let expand = look.expand.clone();
        let detail = open.then(|| {
            let lines: Vec<String> = if call.diff.is_empty() {
                call.result.clone().unwrap_or_default().lines().take(40).map(String::from).collect()
            } else {
                call.diff.clone()
            };
            code_block(lines, theme)
        });
        return div()
            .id(SharedString::from(id))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .px(px(12.0))
            .child(call_line(call, live, open, look))
            .children(detail)
            .on_click(move |_, window, cx| expand(index, window, cx))
            .into_any_element();
    }
    match message.role {
        ChatRole::User => {
            if let Some(line) = command(&message.text) {
                let output = (!message.output.is_empty()).then(|| {
                    div()
                        .ml(px(18.0))
                        .px(px(8.0))
                        .py(px(4.0))
                        .bg(theme.surface)
                        .text_size(px(ui::SMALL))
                        .text_color(theme.muted)
                        .children(message.output.lines().take(80).map(|line| div().child(line.to_string())))
                });
                return div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .px(px(12.0))
                    .child(
                        div()
                            .flex()
                            .gap(px(6.0))
                            .text_color(theme.accent)
                            .child(div().flex_none().child(icons::TERMINAL))
                            .child(div().flex_1().min_w_0().child(line.to_string())),
                    )
                    .children(output)
                    .into_any_element();
            }
            let text = message
                .text
                .lines()
                .map(|line| quoted(line).map_or(line.to_string(), |quote| format!("> {quote}")))
                .collect::<Vec<_>>()
                .join("\n");
            div()
                .flex()
                .justify_end()
                .pl(px(40.0))
                .pr(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .min_w_0()
                        .px(px(10.0))
                        .py(px(8.0))
                        .bg(theme.accent.opacity(0.14))
                        .children(pictures(shown))
                        .when(!text.trim().is_empty(), |this| {
                            this.child(markdown(&id, &text, look.links, theme, &look.open))
                        }),
                )
                .into_any_element()
        }
        _ => div()
            .px(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .bg(theme.surface)
                    .when(message.error, |this| this.text_color(theme.red))
                    .child(markdown(&id, &message.text, look.links, theme, &look.open))
                    .children(pictures(shown)),
            )
            .into_any_element(),
    }
}

pub fn pending(text: &str, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .justify_end()
        .pl(px(40.0))
        .pr(px(12.0))
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .px(px(10.0))
                .py(px(8.0))
                .border_1()
                .border_color(theme.border)
                .text_color(theme.muted)
                .child(div().flex_1().min_w_0().child(text.to_string()))
                .child(div().flex_none().text_color(theme.faint).child(icons::CLOCK)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_link_tokens_and_shortens_them() {
        let link = ChatLink { token: "src/a.rs:5".into(), path: Some("/p/src/a.rs".into()), ..Default::default() };
        let links = HashMap::from([(link.token.clone(), link.clone())]);
        let found = tokens("see `src/a.rs:5`.", &links);
        assert_eq!(found.iter().map(|(range, _)| range.clone()).collect::<Vec<_>>(), vec![5..15]);
        assert_eq!(label(&link), "a.rs:5");
        assert_eq!(command("! ls"), Some("ls"));
        assert_eq!(command("/model opus"), Some("/model opus"));
        assert_eq!(command("/a/b path"), None);
        assert_eq!(images("see [Image #2]"), format!("see {}", image_label(2)));
    }
}
