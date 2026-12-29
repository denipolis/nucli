use std::io::BufRead;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, Context, CursorStyle, Entity, InteractiveElement, IntoElement, ListHorizontalSizingBehavior,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement, Render, ScrollStrategy,
    Stateful, StatefulInteractiveElement, Styled, StyledImage, Task, UniformListScrollHandle, WeakEntity, Window, div,
    img, px, uniform_list,
};

use crate::chat_text::{Code, Colors, Paint, Selection, Spot, Tabs, colored, line_tokens};
use crate::hover_card::{Act, Build, Preview};
use crate::messages::Picture;
use crate::session::{Session, SessionEvent};
use crate::uplink::files;
use crate::uplink::protocol::{Request, Response};
use crate::uplink::wire::Key;
use crate::video_view::{VideoView, clock};
use crate::{icons, ui};

const LINES: usize = 1000;
const ABOVE: usize = 200;
const BEFORE: usize = 3;
const TALL: usize = 16;
const WIDE: usize = 1000;
const IMAGE_WIDTH: f32 = 480.0;
const IMAGE_HEIGHT: f32 = 360.0;
const IMAGE_LIMIT: u64 = 33554432;

type Excerpt = Result<(usize, Vec<String>), String>;

struct Page {
    first: usize,
    lines: Vec<String>,
    colors: Option<Colors>,
    widest: usize,
}

pub trait Select: Sized + 'static {
    fn select(&mut self, act: impl FnOnce(&mut Selection), cx: &mut Context<Self>);
}

pub fn selectable<T: Select>(this: Stateful<gpui::Div>, cx: &mut Context<T>) -> Stateful<gpui::Div> {
    let release = |selection: &mut Selection, position| {
        selection.release(position);
        selection.menu = None;
    };
    this.cursor(CursorStyle::IBeam)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|view, event: &MouseDownEvent, _, cx| {
                view.select(|selection| selection.press(event.position, event.click_count), cx)
            }),
        )
        .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
            if event.pressed_button == Some(MouseButton::Left) {
                view.select(
                    |selection| {
                        if selection.pressed.is_some() {
                            selection.drag(event.position)
                        }
                    },
                    cx,
                )
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |view, event: &MouseUpEvent, _, cx| {
                view.select(|selection| release(selection, event.position), cx)
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(move |view, event: &MouseUpEvent, _, cx| {
                view.select(|selection| release(selection, event.position), cx)
            }),
        )
}

pub fn on_file(session: &WeakEntity<Session>, path: PathBuf, line: Option<usize>, local: bool) -> Build {
    let session = session.clone();
    Rc::new(move |close, cx| {
        let remote = host(&session, cx);
        let (owner, target) = (session.clone(), path.clone());
        let path = match session.read_with(cx, |session, _| session.remote.clone()) {
            Ok(Some(remote)) if !local => PathBuf::from(remote.scoped(&path.to_string_lossy())),
            _ => path.clone(),
        };
        let open: Act = Rc::new(move |cx| {
            let _ = owner.update(cx, |_, cx| cx.emit(SessionEvent::OpenPath(target.clone(), line)));
            close(cx);
        });
        let open = (!local || remote.is_none()).then_some(open);
        file(path, line, remote.filter(|_| !local), open, cx)
    })
}

pub fn on_picture(session: &WeakEntity<Session>, picture: Picture) -> Build {
    let session = session.clone();
    Rc::new(move |close, cx| {
        let (owner, image) = (session.clone(), picture.image.clone());
        let open: Act = Rc::new(move |cx| {
            let _ = owner.update(cx, |session, cx| session.open_image(image.clone(), cx));
            close(cx);
        });
        let picture = Some(Ok(picture.clone()));
        still(cx.new(|_| ImagePreview { path: None, picture, open: Some(open) }))
    })
}

fn still(view: Entity<impl Render>) -> Preview {
    Preview { view: view.into(), selected: Rc::new(|_| None) }
}

pub fn open_button(open: &Act, theme: &crate::theme::Theme) -> Stateful<gpui::Div> {
    let open = open.clone();
    div()
        .id("preview-open")
        .flex_none()
        .cursor_pointer()
        .text_color(theme.faint)
        .hover(|style| style.text_color(theme.accent))
        .child(format!("{} open", icons::OPEN))
        .on_click(move |_, _, cx| open(cx))
}

fn host(session: &WeakEntity<Session>, cx: &App) -> Option<Key> {
    session.read_with(cx, |session, _| session.remote.as_ref().map(|remote| remote.key)).ok()?
}

fn file(path: PathBuf, line: Option<usize>, remote: Option<Key>, open: Option<Act>, cx: &mut App) -> Preview {
    if crate::editor::is_image(&path) {
        let read = match remote {
            Some(key) => remote_picture(key, &path, cx),
            None => local_picture(path.clone(), cx),
        };
        return image_preview(path, read, open, cx);
    }
    if crate::video::is_video(&path) {
        return match remote {
            Some(_) => image_preview(path, Task::ready(Err("the video loads when it opens".into())), open, cx),
            None => still(cx.new(|cx| VideoPreview::new(path, open, cx))),
        };
    }
    let read = match remote {
        Some(key) => remote_excerpt(key, &path, line, cx),
        None => {
            let path = path.clone();
            cx.background_executor().spawn(async move {
                let file = std::fs::File::open(path).map_err(|_| "file not found".to_string())?;
                excerpt(std::io::BufReader::new(file), line).ok_or_else(|| "not a text file".to_string())
            })
        }
    };
    let view = cx.new(|cx: &mut Context<FilePreview>| {
        let named = path.clone();
        let read = cx.background_executor().spawn(async move { read.await.map(|found| page(&named, found)) });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                if let (Ok(page), Some(line)) = (&read, this.line) {
                    let top = line.saturating_sub(page.first + BEFORE);
                    this.scroll.scroll_to_item_strict(top, ScrollStrategy::Top);
                }
                this.page = Some(read);
                cx.notify();
            });
        })
        .detach();
        let (selection, scroll) = (Selection::default(), UniformListScrollHandle::new());
        FilePreview { path, line, page: None, open, selection, scroll }
    });
    let picked = view.clone();
    Preview { view: view.into(), selected: Rc::new(move |cx| picked.read(cx).selected()) }
}

fn page(path: &Path, (first, lines): (usize, Vec<String>)) -> Page {
    let rows: Vec<&str> = lines.iter().map(String::as_str).collect();
    let colors =
        path.extension().and_then(|extension| extension.to_str()).and_then(|extension| line_tokens(extension, &rows));
    let widest = (0..lines.len()).max_by_key(|at| lines[*at].chars().count()).unwrap_or(0);
    Page { first, colors, widest, lines }
}

fn image_preview(path: PathBuf, read: Task<Result<Picture, String>>, open: Option<Act>, cx: &mut App) -> Preview {
    still(cx.new(|cx: &mut Context<ImagePreview>| {
        cx.spawn(async move |this, cx| {
            let picture = read.await;
            let _ = this.update(cx, |this, cx| {
                this.picture = Some(picture);
                cx.notify();
            });
        })
        .detach();
        ImagePreview { path: Some(path), picture: None, open }
    }))
}

fn local_picture(path: PathBuf, cx: &App) -> Task<Result<Picture, String>> {
    cx.background_executor()
        .spawn(async move { crate::messages::picture_file(&path).ok_or_else(|| "not an image".to_string()) })
}

fn remote_picture(key: Key, path: &Path, cx: &mut App) -> Task<Result<Picture, String>> {
    let (project, relative) = match files::source(&key, &path.to_string_lossy(), cx) {
        Ok(source) => source,
        Err(reason) => return Task::ready(Err(reason)),
    };
    let fetched = files::fetch(key, Path::new(&project), &relative, IMAGE_LIMIT, cx);
    cx.background_executor().spawn(async move {
        let file = fetched.await?;
        let picture = crate::messages::picture_file(&file);
        let _ = std::fs::remove_file(&file);
        let _ = file.parent().map(std::fs::remove_dir);
        picture.ok_or_else(|| "not an image".to_string())
    })
}

fn remote_excerpt(key: Key, path: &Path, line: Option<usize>, cx: &mut App) -> Task<Excerpt> {
    let (project, path) = match files::source(&key, &path.to_string_lossy(), cx) {
        Ok(source) => source,
        Err(reason) => return Task::ready(Err(reason)),
    };
    let Some(uplink) = crate::uplink::uplink(cx) else { return Task::ready(Err("Uplink is off.".into())) };
    let answered = uplink.update(cx, |uplink, _| uplink.ask(key, Request::File { project, path }));
    cx.background_executor().spawn(async move {
        match answered.await {
            Ok(Response::File { binary: true, .. }) => Err("not a text file".into()),
            Ok(Response::File { text, truncated, .. }) => match excerpt(text.as_bytes(), line) {
                Some((_, lines)) if truncated && lines.is_empty() => Err("too large to preview".into()),
                found => found.ok_or_else(|| "not a text file".to_string()),
            },
            Ok(Response::Failed { reason }) => Err(reason),
            _ => Err("The other computer did not answer.".into()),
        }
    })
}

fn excerpt(reader: impl BufRead, line: Option<usize>) -> Option<(usize, Vec<String>)> {
    let first = line.map_or(1, |line| line.saturating_sub(ABOVE).max(1));
    let lines: Vec<String> = reader
        .split(b'\n')
        .skip(first - 1)
        .take(LINES)
        .map_while(Result::ok)
        .map(|bytes| {
            let line = String::from_utf8_lossy(&bytes).trim_end_matches('\r').replace('\t', "    ");
            line.chars().take(WIDE).collect()
        })
        .collect();
    (!lines.iter().any(|line| line.contains('\0'))).then_some((first, lines))
}

fn fit(width: u32, height: u32) -> (f32, f32) {
    if width == 0 || height == 0 {
        return (IMAGE_WIDTH, IMAGE_HEIGHT);
    }
    let scale = (IMAGE_WIDTH / width as f32).min(IMAGE_HEIGHT / height as f32).min(1.0);
    ((width as f32 * scale).round(), (height as f32 * scale).round())
}

fn frame(cx: &App) -> gpui::Div {
    let theme = ui::theme(cx);
    let size = crate::settings::here(cx).ui_font_size();
    div()
        .min_h_0()
        .font_family(crate::settings::FONT)
        .text_size(px(size))
        .line_height(px((size * 1.5).round()))
        .flex()
        .flex_col()
        .text_color(theme.text)
        .bg(theme.elevated)
        .border_1()
        .border_color(theme.border)
}

fn header(path: &Path, line: Option<usize>, open: Option<&Act>, cx: &App) -> gpui::Div {
    let theme = ui::theme(cx);
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let (glyph, color) = icons::file(&name);
    let folder = path.parent().map(crate::paths::display).unwrap_or_default();
    div()
        .flex()
        .flex_none()
        .gap(px(8.0))
        .px(px(6.0))
        .border_b_1()
        .border_color(theme.border)
        .child(div().flex_none().text_color(color.color(theme.dark)).child(glyph))
        .child(div().flex_none().child(name))
        .children(line.map(|line| div().flex_none().text_color(theme.faint).child(format!(":{line}"))))
        .child(div().min_w_0().truncate().text_color(theme.faint).child(folder))
        .child(div().flex_1())
        .children(open.map(|open| open_button(open, &theme)))
}

pub struct FilePreview {
    path: PathBuf,
    line: Option<usize>,
    page: Option<Result<Page, String>>,
    open: Option<Act>,
    selection: Selection,
    scroll: UniformListScrollHandle,
}

impl Select for FilePreview {
    fn select(&mut self, act: impl FnOnce(&mut Selection), cx: &mut Context<Self>) {
        act(&mut self.selection);
        cx.notify();
    }
}

fn picked(lines: &[String], from: Spot, to: Spot) -> String {
    let slice = |at: usize| {
        let line = &lines[at];
        let start = if at == from.line { from.offset.min(line.len()) } else { 0 };
        let end = if at == to.line { to.offset.min(line.len()) } else { line.len() };
        line.get(start..end).unwrap_or_default()
    };
    (from.line..=to.line.min(lines.len().saturating_sub(1))).map(slice).collect::<Vec<_>>().join("\n")
}

impl FilePreview {
    fn selected(&self) -> Option<String> {
        let page = self.page.as_ref()?.as_ref().ok()?;
        let (from, to) = self.selection.ordered()?;
        Some(picked(&page.lines, from, to)).filter(|text| !text.is_empty())
    }

    fn rows(&self, shown: Range<usize>, cx: &App) -> Vec<gpui::Div> {
        let Some(Ok(page)) = &self.page else { return Vec::new() };
        let theme = ui::theme(cx);
        let (tabs, links, code) = (Tabs::default(), Default::default(), Code::default());
        let paint = Paint {
            theme: &theme,
            range: self.selection.ordered(),
            runs: &self.selection.runs,
            links: &links,
            tabs: &tabs,
            size: crate::settings::here(cx).ui_font_size(),
            session: WeakEntity::new_invalid(),
            query: "",
            current: None,
            code: &code,
            images: &[],
            hover: None,
        };
        let digits = (page.first + page.lines.len()).to_string().len();
        shown
            .map(|at| {
                let number = page.first + at;
                let tokens = page.colors.as_ref().and_then(|colors| colors.get(at)).map_or(&[][..], Vec::as_slice);
                div()
                    .flex()
                    .gap(px(10.0))
                    .px(px(6.0))
                    .min_w_full()
                    .whitespace_nowrap()
                    .when(Some(number) == self.line, |this| this.bg(theme.selection))
                    .child(div().flex_none().text_color(theme.faint).child(format!("{number:>digits$}")))
                    .child(colored(&page.lines[at], Some((0, at, 0)), false, tokens, &paint))
            })
            .collect()
    }
}

impl Render for FilePreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ui::theme(cx);
        self.selection.runs.borrow_mut().clear();
        let note = |text: String| div().px(px(6.0)).py(px(4.0)).text_color(theme.faint).child(text).into_any_element();
        let body = match &self.page {
            None => {
                let ring = crate::spinner::loading("Reading");
                div().px(px(6.0)).py(px(4.0)).text_color(theme.accent).child(ring).into_any_element()
            }
            Some(Err(reason)) => note(reason.clone()),
            Some(Ok(page)) if page.lines.is_empty() => note("empty".into()),
            Some(Ok(page)) => {
                let (count, widest) = (page.lines.len(), page.widest);
                let size = crate::settings::here(cx).ui_font_size();
                let rows = cx.processor(|this: &mut Self, shown: Range<usize>, _, cx| this.rows(shown, cx));
                let list = uniform_list("preview-lines", count, rows)
                    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                    .with_width_from_item(Some(widest))
                    .track_scroll(&self.scroll)
                    .size_full();
                let tall = px((size * 1.5).round() * count.min(TALL) as f32);
                let body = div().id("preview-body").my(px(4.0)).min_h_0().h(tall).child(list);
                selectable(body, cx).into_any_element()
            }
        };
        frame(cx).w(px(640.0)).child(header(&self.path, self.line, self.open.as_ref(), cx)).child(body)
    }
}

pub struct ImagePreview {
    path: Option<PathBuf>,
    picture: Option<Result<Picture, String>>,
    open: Option<Act>,
}

impl Render for ImagePreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ui::theme(cx);
        let body = match &self.picture {
            Some(Ok(picture)) => {
                let (width, height) = fit(picture.width, picture.height);
                img(picture.image.clone()).w(px(width)).h(px(height)).object_fit(ObjectFit::Contain).into_any_element()
            }
            Some(Err(reason)) => div().text_color(theme.faint).child(reason.clone()).into_any_element(),
            None => div()
                .w(px(IMAGE_WIDTH))
                .h(px(IMAGE_HEIGHT))
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.accent)
                .child(crate::spinner::loading("Loading"))
                .into_any_element(),
        };
        let size = self
            .picture
            .as_ref()
            .and_then(|picture| picture.as_ref().ok())
            .map(|picture| (picture.width, picture.height));
        let width = size.map_or(IMAGE_WIDTH, |(width, height)| fit(width, height).0).max(IMAGE_WIDTH / 2.0);
        frame(cx)
            .w(px(width + 14.0))
            .children(self.path.as_ref().map(|path| header(path, None, self.open.as_ref(), cx)))
            .child(div().p(px(6.0)).child(body))
            .children(size.map(|(width, height)| {
                div()
                    .flex()
                    .px(px(6.0))
                    .pb(px(4.0))
                    .text_color(theme.faint)
                    .child(format!("{width}×{height}"))
                    .child(div().flex_1())
                    .children(self.open.as_ref().filter(|_| self.path.is_none()).map(|open| open_button(open, &theme)))
            }))
    }
}

pub struct VideoPreview {
    path: PathBuf,
    video: Entity<VideoView>,
    open: Option<Act>,
}

impl VideoPreview {
    fn new(path: PathBuf, open: Option<Act>, cx: &mut Context<Self>) -> Self {
        let video = cx.new(|cx| VideoView::new(&path, None, cx));
        cx.observe(&video, |_, _, cx| cx.notify()).detach();
        VideoPreview { path, video, open }
    }
}

impl Render for VideoPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ui::theme(cx);
        let video = self.video.read(cx);
        let details = video.details();
        let (width, height) = details.map_or((IMAGE_WIDTH, IMAGE_HEIGHT), |details| fit(details.width, details.height));
        let body = match video.error() {
            Some(reason) => div().text_color(theme.faint).child(reason.to_string()),
            None => div().w(px(width)).h(px(height)).child(self.video.clone()),
        };
        frame(cx)
            .w(px(width.max(IMAGE_WIDTH / 2.0) + 14.0))
            .child(header(&self.path, None, self.open.as_ref(), cx))
            .child(div().p(px(6.0)).child(body))
            .children(details.map(|details| {
                div()
                    .flex()
                    .px(px(6.0))
                    .pb(px(4.0))
                    .text_color(theme.faint)
                    .child(format!("{}×{}", details.width, details.height))
                    .child(div().flex_1())
                    .child(clock(details.duration))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_lines_around_a_line() {
        let text: String = (1..=3000).map(|line| format!("line {line}\n")).collect();
        let read = |line| {
            let (first, lines) = excerpt(text.as_bytes(), line).unwrap();
            (first, lines[0].clone(), lines.len())
        };
        assert_eq!(read(None), (1, "line 1".to_string(), LINES));
        assert_eq!(read(Some(10)), (1, "line 1".to_string(), LINES));
        assert_eq!(read(Some(1000)), (800, "line 800".to_string(), LINES));
        assert_eq!(read(Some(2990)), (2790, "line 2790".to_string(), 211));
        let lines = ["one two", "three", "four five"].map(str::to_string);
        let spot = |line, offset| Spot { line, offset, ..Spot::default() };
        assert_eq!(picked(&lines, spot(0, 4), spot(2, 4)), "two\nthree\nfour");
        assert_eq!(picked(&lines, spot(1, 1), spot(1, 3)), "hr");
        assert_eq!(fit(960, 540), (480.0, 270.0));
        assert_eq!(fit(100, 50), (100.0, 50.0));
    }
}
