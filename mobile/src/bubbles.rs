use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Div, FontStyle, FontWeight, HighlightStyle, InteractiveElement, InteractiveText, IntoElement,
    ObjectFit, ParentElement, SharedString, StatefulInteractiveElement, StrikethroughStyle, Styled, StyledImage,
    StyledText, UnderlineStyle, Window, div, img, px, rems,
};
use nucli_core::icons;
use nucli_core::markdown::{Block, alignments, block, cells, image_label, image_tags, marked, quoted};
use nucli_core::react;
use nucli_core::spinner;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::{ChatCall, ChatLink, ChatRole, ChatTaskKind};

use crate::chat::Shown;
use crate::ui;

pub type Open = Rc<dyn Fn(ChatLink, &mut Window, &mut App)>;
pub type Tap = Rc<dyn Fn(usize, &mut Window, &mut App)>;
pub type Media<'a> = dyn Fn(bool, String, String, String) -> AnyElement + 'a;
pub type Pick = Rc<dyn Fn(String, &mut Window, &mut App)>;

const PICTURE: f32 = 220.0;
const CELL: usize = 24;
const TRIM: &[char] = &['`', '"', '\'', '(', ')', '[', ']', '<', '>', ',', ';', '!', '?', '*'];

pub fn label(link: &ChatLink) -> String {
    let Some(path) = &link.path else { return link.token.clone() };
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let suffix = link.token.rfind(name).map_or("", |at| &link.token[at + name.len()..]);
    let suffix = if suffix.starts_with(':') { suffix } else { "" };
    format!("{}{name}{suffix}", if link.token.starts_with('@') { "@" } else { "" })
}

pub(crate) fn link_word(word: &str) -> &str {
    word.trim_start_matches(TRIM).trim_end_matches(|character| TRIM.contains(&character) || ".:…".contains(character))
}

fn tokens(line: &str, links: &HashMap<String, ChatLink>) -> Vec<(Range<usize>, ChatLink)> {
    let link = |token: &str| links.get(token).filter(|link| link.folder.is_none());
    let spaced = nucli_core::links::located(line, None, &|token| link(token).filter(|_| token.contains(' ')));
    let mut spaced = spaced.into_iter().map(|(range, _, link)| (range, link.clone())).peekable();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(skip) = line[at..].find(|character: char| !character.is_whitespace()) {
        let start = at + skip;
        let word = line[start..].find(char::is_whitespace).map_or(line.len(), |length| start + length);
        if let Some((range, link)) = spaced.next_if(|(range, _)| range.start < word) {
            at = range.end;
            found.push((range, link));
            continue;
        }
        let rest = &line[start..];
        let quoted = nucli_core::quoted::path(rest);
        let word = &rest[..quoted.or_else(|| rest.find(char::is_whitespace)).unwrap_or(rest.len())];
        at = start + word.len();
        let trimmed = if quoted.is_some() { word } else { link_word(word) };
        let offset = word.find(trimmed).unwrap_or(0);
        if let Some(known) = link(trimmed).or_else(|| link(word)) {
            let token = if link(trimmed).is_some() { trimmed } else { word };
            let begin = start + if token == trimmed { offset } else { 0 };
            found.push((begin..begin + token.len(), known.clone()));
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
        let link = match nucli_core::markdown::file_link(&url) {
            Some((path, line)) => ChatLink { token: url.clone(), path: Some(path), line, ..Default::default() },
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

pub fn markdown(
    id: &str,
    text: &str,
    links: &HashMap<String, ChatLink>,
    theme: &Theme,
    open: &Open,
    visual_scale: Option<f32>,
    media: &Media<'_>,
) -> Div {
    let mut body = div().flex().flex_col().gap(px(2.0)).min_w_0();
    let mut code: Option<(&str, char, usize, Vec<String>)> = None;
    let mut count = 0;
    let mut rest = text.lines().enumerate().peekable();
    while let Some((index, line)) = rest.next() {
        let id = SharedString::from(format!("{id}-{index}"));
        if let Some((opening, marker, length, lines)) = code.as_mut() {
            if nucli_core::viz::closing_fence(line, *marker, *length) {
                let start = opening.as_ptr().addr() - text.as_ptr().addr();
                let end = line.as_ptr().addr() - text.as_ptr().addr();
                let body_start = text[start..].find('\n').map_or(end, |offset| start + offset + 1);
                let source = &text[body_start..end];
                let visual =
                    visual_scale.and_then(|_| nucli_core::viz::assistant_visual(opening, source, Some(line), count));
                if let Some(visual) = visual {
                    count += 1;
                    let preview =
                        nucli_core::viz_view::render(visual, theme, id.to_string(), visual_scale.unwrap_or(1.), media);
                    let source = text[start..end + line.len()].to_string();
                    body = body.child(preview).child(
                        div()
                            .id(SharedString::from(format!("{id}-source")))
                            .text_color(theme.accent)
                            .child("Copy visualization source")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(source.clone()))
                            }),
                    );
                } else {
                    if visual_scale.is_some() && *opening == "```viz" {
                        lines.insert(0, opening.to_string());
                        lines.push(line.to_string());
                    }
                    body = body.child(code_block(std::mem::take(lines), theme));
                }
                code = None;
            } else {
                lines.push(line.to_string());
            }
            continue;
        }
        if let Some((marker, length, _)) = nucli_core::viz::fence(line) {
            code = Some((line, marker, length, Vec::new()));
            continue;
        }
        if line.trim().is_empty() {
            body = body.child(div().h(px(6.0)));
            continue;
        }
        if line.trim_start().starts_with('|')
            && let Some(aligns) = rest.peek().and_then(|(_, next)| alignments(next))
        {
            rest.next();
            let mut rows = vec![cells(line)];
            while let Some((_, row)) = rest.next_if(|(_, row)| row.trim_start().starts_with('|')) {
                rows.push(cells(row));
            }
            body = body.child(table(id, &rows, &aligns, links, theme, open));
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
    if let Some((opening, _, _, mut lines)) = code {
        if visual_scale.is_some() && opening == "```viz" {
            lines.insert(0, opening.to_string());
        }
        body = body.child(code_block(lines, theme));
    }
    body
}

fn table(
    id: SharedString,
    rows: &[Vec<String>],
    aligns: &[(bool, bool)],
    links: &HashMap<String, ChatLink>,
    theme: &Theme,
    open: &Open,
) -> AnyElement {
    let widths: Vec<usize> = (0..aligns.len())
        .map(|column| {
            let texts = rows.iter().filter_map(|cells| cells.get(column));
            texts.map(|text| marked(text).0.chars().count()).max().unwrap_or(0).clamp(1, CELL)
        })
        .collect();
    let body = rows.iter().enumerate().map(|(row, cells)| {
        div()
            .flex()
            .when(row == 0, |this| this.font_weight(FontWeight::BOLD))
            .when(row > 0, |this| this.border_t_1().border_color(theme.border))
            .children(widths.iter().zip(aligns).enumerate().map(|(column, (width, &(left, right)))| {
                let text = cells.get(column).map_or("", String::as_str);
                let id = SharedString::from(format!("{id}-{row}-{column}"));
                div()
                    .flex()
                    .flex_none()
                    .px(px(8.0))
                    .py(px(4.0))
                    .when(column > 0, |this| this.border_l_1().border_color(theme.border))
                    .child(
                        div()
                            .w(rems((width + 1) as f32 * 0.6))
                            .when(left && right, |this| this.text_center())
                            .when(right && !left, |this| this.text_right())
                            .child(inline(id, text, links, theme, open)),
                    )
            }))
    });
    div()
        .id(id.clone())
        .flex()
        .overflow_x_scroll()
        .child(div().flex().flex_col().flex_none().border_1().border_color(theme.border).children(body))
        .into_any_element()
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
        .text_size(ui::small())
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

pub fn command(text: &str) -> Option<&str> {
    if text.starts_with('!') {
        return Some(text.trim_start_matches('!').trim_start());
    }
    let name = text.strip_prefix('/')?.split(char::is_whitespace).next()?;
    (!name.is_empty() && !name.contains('/')).then_some(text)
}

fn call_line(call: &ChatCall, live: bool, open: bool, look: &Look) -> Div {
    let theme = look.theme;
    let detail = look.links.get(&call.detail).map_or_else(|| call.detail.clone(), label);
    let (dot, color) = if live {
        (spinner::MARK, theme.accent)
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
        .child(div().flex_none().text_color(color).child(spinner::text(dot)))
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

const REACTION: f32 = 16.0;

pub struct Look<'a> {
    pub theme: &'a Theme,
    pub links: &'a HashMap<String, ChatLink>,
    pub open: Open,
    pub media: &'a Media<'a>,
    pub visual_scale: f32,
    pub expand: Tap,
    pub agent: Pick,
    pub expanded: &'a HashSet<usize>,
    pub working: bool,
    pub reaction: Option<&'static str>,
}

pub fn bubble(index: usize, shown: &Shown, latest: bool, look: &Look) -> AnyElement {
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
            .child(div().flex_none().text_size(ui::small()).text_color(theme.faint).child(status));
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
        let live = latest && look.working && call.result.is_none();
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
    if shown.text.is_empty() && shown.pictures.is_empty() && !shown.reactions.is_empty() {
        return div()
            .flex()
            .px(px(12.0))
            .when(message.role == ChatRole::User, |this| this.justify_end())
            .children(shown.reactions.iter().map(|reaction| react::glyph(reaction.emoji, px(REACTION))))
            .into_any_element();
    }
    let own = message.role == ChatRole::User;
    let reaction = look.reaction.map(|emoji| {
        let place = div().absolute().child(react::glyph(emoji, px(REACTION)));
        if own { place.bottom(px(-6.0)).left(px(-17.0)) } else { place.bottom(px(-12.0)).right(px(-4.0)) }
    });
    match message.role {
        ChatRole::User => {
            if let Some(line) = command(&shown.text) {
                let output = (!message.output.is_empty()).then(|| {
                    div()
                        .ml(px(18.0))
                        .px(px(8.0))
                        .py(px(4.0))
                        .bg(theme.surface)
                        .text_size(ui::small())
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
            let text = shown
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
                        .relative()
                        .children(pictures(shown))
                        .when(!text.trim().is_empty(), |this| {
                            this.child(markdown(&id, &text, look.links, theme, &look.open, None, look.media))
                        })
                        .children(reaction),
                )
                .into_any_element()
        }
        _ => div()
            .px(px(12.0))
            .when(reaction.is_some(), |this| this.pb(px(6.0)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .bg(theme.surface)
                    .relative()
                    .when(message.error, |this| this.text_color(theme.red))
                    .child(markdown(
                        &id,
                        &shown.text,
                        look.links,
                        theme,
                        &look.open,
                        (message.role == ChatRole::Assistant).then_some(look.visual_scale),
                        look.media,
                    ))
                    .children(pictures(shown))
                    .children(reaction),
            )
            .into_any_element(),
    }
}

pub fn pending(text: &str, sending: bool, theme: &Theme) -> AnyElement {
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
                .child(div().flex_none().map(|this| match sending {
                    true => this.text_color(theme.accent).child(spinner::loading("Sending")),
                    false => this.text_color(theme.faint).child(icons::CLOCK),
                })),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_report_renders_media_only_after_complete_assistant_fences() {
        let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
        let received = seen.clone();
        let media = move |video, path, _: String, _: String| {
            received.borrow_mut().push((video, path));
            div().into_any_element()
        };
        let open: Open = Rc::new(|_, _, _| {});
        let text = include_str!("../../src/chat/fixtures/reports.md");
        let mixed = format!(
            "```viz\nimage\nchart.png\n```\n```viz\nvideo\nclip.mp4\n```\n{text}\n\n```viz\nimage\npartial.png"
        );
        for dark in [false, true] {
            let theme = nucli_core::theme::resolve("auto", dark, &[]);
            let _ = markdown("report", &mixed, &HashMap::new(), &theme, &open, Some(1.), &media);
            assert!(seen.borrow().contains(&(false, "chart.png".into())));
            assert!(seen.borrow().contains(&(true, "clip.mp4".into())));
            assert!(!seen.borrow().contains(&(false, "partial.png".into())));
            seen.borrow_mut().clear();
            let _ = markdown("stream", "```viz\nimage\npartial.png", &HashMap::new(), &theme, &open, Some(1.), &media);
            assert!(seen.borrow().is_empty());
            let repeated = "```viz\nimage\nchart.png\n```\n".repeat(17);
            let _ = markdown("limit", &repeated, &HashMap::new(), &theme, &open, Some(1.), &media);
            assert_eq!(seen.borrow().len(), 16);
            seen.borrow_mut().clear();
            let _ = markdown("user", &mixed, &HashMap::new(), &theme, &open, None, &media);
            assert!(seen.borrow().is_empty());
        }
    }

    #[test]
    fn finds_link_tokens_and_shortens_them() {
        let link = ChatLink { token: "src/a.rs:5".into(), path: Some("/p/src/a.rs".into()), ..Default::default() };
        let links = HashMap::from([(link.token.clone(), link.clone())]);
        let found = tokens("see `src/a.rs:5`.", &links);
        assert_eq!(found.iter().map(|(range, _)| range.clone()).collect::<Vec<_>>(), vec![5..15]);
        assert_eq!(label(&link), "a.rs:5");
        let token = "'/p/a b/tour.mp4'";
        let video = ChatLink { token: token.into(), path: Some("/p/a b/tour.mp4".into()), ..Default::default() };
        let found = tokens(&format!("see {token} now"), &HashMap::from([(video.token.clone(), video.clone())]));
        assert_eq!(found.iter().map(|(range, _)| range.clone()).collect::<Vec<_>>(), vec![4..4 + token.len()]);
        assert_eq!(label(&video), "tour.mp4");
        let bed = "~/Bed Plans/north bed.md:4-5";
        let file = ChatLink { token: bed.into(), path: Some("/h/Bed Plans/north bed.md".into()), ..Default::default() };
        let shed = ChatLink { token: "~/Shed".into(), folder: Some("/h/Shed".into()), ..Default::default() };
        let known = HashMap::from([link.clone(), file.clone(), shed].map(|link| (link.token.clone(), link)));
        let line = format!("in (`{bed}`) and src/a.rs:5, not ~/Shed");
        let found = tokens(&line, &known);
        assert_eq!(found.iter().map(|(range, _)| &line[range.clone()]).collect::<Vec<_>>(), [bed, "src/a.rs:5"]);
        assert_eq!(label(&file), "north bed.md:4-5");
        assert_eq!(command("! ls"), Some("ls"));
        assert_eq!(command("/model opus"), Some("/model opus"));
        assert_eq!(command("/a/b path"), None);
        assert_eq!(images("see [Image #2]"), format!("see {}", image_label(2)));
    }
}
