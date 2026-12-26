use std::io::BufRead;
use std::path::{Path, PathBuf};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyView, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ObjectFit, ParentElement, Render,
    Styled, StyledImage, Task, WeakEntity, Window, div, img, px,
};

use crate::chat_text::{Code, Paint, Runs, Tabs, code_tokens, colored};
use crate::messages::Picture;
use crate::session::Session;
use crate::uplink::files;
use crate::uplink::protocol::{Request, Response};
use crate::uplink::wire::Key;
use crate::video_view::{VideoView, clock};
use crate::{icons, ui};

const LINES: usize = 16;
const BEFORE: usize = 3;
const IMAGE_WIDTH: f32 = 480.0;
const IMAGE_HEIGHT: f32 = 360.0;
const IMAGE_LIMIT: u64 = 33554432;

type Excerpt = Result<(usize, Vec<String>), String>;

pub fn host(session: &WeakEntity<Session>, cx: &App) -> Option<Key> {
    session.read_with(cx, |session, _| session.remote.as_ref().map(|remote| remote.key)).ok()?
}

pub fn file(path: PathBuf, line: Option<usize>, remote: Option<Key>, cx: &mut App) -> AnyView {
    if crate::editor::is_image(&path) {
        let read = match remote {
            Some(key) => remote_picture(key, &path, cx),
            None => local_picture(path.clone(), cx),
        };
        return image_preview(path, read, cx);
    }
    if crate::video::is_video(&path) {
        return match remote {
            Some(_) => image_preview(path, Task::ready(Err("the video loads when it opens".into())), cx),
            None => cx.new(|cx| VideoPreview::new(path, cx)).into(),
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
    cx.new(|cx: &mut Context<FilePreview>| {
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                this.lines = Some(read);
                cx.notify();
            });
        })
        .detach();
        FilePreview { path, line, lines: None, code: Code::default() }
    })
    .into()
}

pub fn image(path: PathBuf, cx: &mut App) -> AnyView {
    let read = local_picture(path.clone(), cx);
    image_preview(path, read, cx)
}

fn image_preview(path: PathBuf, read: Task<Result<Picture, String>>, cx: &mut App) -> AnyView {
    cx.new(|cx: &mut Context<ImagePreview>| {
        cx.spawn(async move |this, cx| {
            let picture = read.await;
            let _ = this.update(cx, |this, cx| {
                this.picture = Some(picture);
                cx.notify();
            });
        })
        .detach();
        ImagePreview { path: Some(path), picture: None }
    })
    .into()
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
    let fetched = files::download_media(key, Path::new(&project), &relative, IMAGE_LIMIT, cx);
    cx.background_executor().spawn(async move {
        let file = fetched.await.ok_or("could not load the image")?;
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

pub fn picture(picture: Picture, cx: &mut App) -> AnyView {
    cx.new(|_| ImagePreview { path: None, picture: Some(Ok(picture)) }).into()
}

fn excerpt(reader: impl BufRead, line: Option<usize>) -> Option<(usize, Vec<String>)> {
    let first = line.map_or(1, |line| line.saturating_sub(BEFORE).max(1));
    let lines: Vec<String> = reader
        .split(b'\n')
        .skip(first - 1)
        .take(LINES)
        .map_while(Result::ok)
        .map(|bytes| String::from_utf8_lossy(&bytes).trim_end_matches('\r').replace('\t', "    "))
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
        .occlude()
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

fn header(path: &Path, line: Option<usize>, cx: &App) -> gpui::Div {
    let theme = ui::theme(cx);
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let (glyph, color) = icons::file(&name);
    let folder = path.parent().map(crate::paths::display).unwrap_or_default();
    div()
        .flex()
        .gap(px(8.0))
        .px(px(6.0))
        .border_b_1()
        .border_color(theme.border)
        .child(div().flex_none().text_color(color.color(theme.dark)).child(glyph))
        .child(div().flex_none().child(name))
        .children(line.map(|line| div().flex_none().text_color(theme.faint).child(format!(":{line}"))))
        .child(div().min_w_0().truncate().text_color(theme.faint).child(folder))
        .child(div().flex_1())
        .child(div().flex_none().text_color(theme.faint).child(format!("{} open {}", icons::OPEN, icons::CLICK)))
}

pub struct FilePreview {
    path: PathBuf,
    line: Option<usize>,
    lines: Option<Excerpt>,
    code: Code,
}

impl Render for FilePreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ui::theme(cx);
        let size = crate::settings::here(cx).ui_font_size();
        let (runs, tabs, links) = (Runs::default(), Tabs::default(), Default::default());
        let paint = Paint {
            theme: &theme,
            range: None,
            runs: &runs,
            links: &links,
            tabs: &tabs,
            size,
            session: gpui::WeakEntity::new_invalid(),
            query: "",
            current: None,
            code: &self.code,
            images: &[],
        };
        let body = match &self.lines {
            None => vec![div().px(px(6.0)).text_color(theme.accent).child(crate::spinner::loading("Reading"))],
            Some(Err(reason)) => vec![div().px(px(6.0)).text_color(theme.faint).child(reason.clone())],
            Some(Ok((_, lines))) if lines.is_empty() => {
                vec![div().px(px(6.0)).text_color(theme.faint).child("empty")]
            }
            Some(Ok((first, lines))) => {
                let rows: Vec<&str> = lines.iter().map(String::as_str).collect();
                let syntax = self
                    .path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .and_then(|extension| code_tokens(extension, &rows, &paint));
                let digits = (first + lines.len()).to_string().len();
                rows.iter()
                    .enumerate()
                    .map(|(at, text)| {
                        let number = first + at;
                        let tokens = syntax.as_ref().and_then(|syntax| syntax.get(at)).map_or(&[][..], Vec::as_slice);
                        div()
                            .flex()
                            .gap(px(10.0))
                            .px(px(6.0))
                            .when(Some(number) == self.line, |this| this.bg(theme.selection))
                            .child(div().flex_none().text_color(theme.faint).child(format!("{number:>digits$}")))
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(colored(text, None, false, tokens, &paint)),
                            )
                    })
                    .collect()
            }
        };
        frame(cx)
            .w(px(640.0))
            .child(header(&self.path, self.line, cx))
            .child(div().py(px(4.0)).overflow_hidden().children(body))
    }
}

pub struct ImagePreview {
    path: Option<PathBuf>,
    picture: Option<Result<Picture, String>>,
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
            None => div().w(px(IMAGE_WIDTH)).h(px(IMAGE_HEIGHT)).into_any_element(),
        };
        let size = self
            .picture
            .as_ref()
            .and_then(|picture| picture.as_ref().ok())
            .map(|picture| (picture.width, picture.height));
        let width = size.map_or(IMAGE_WIDTH, |(width, height)| fit(width, height).0).max(IMAGE_WIDTH / 2.0);
        frame(cx)
            .w(px(width + 14.0))
            .children(self.path.as_ref().map(|path| header(path, None, cx)))
            .child(div().p(px(6.0)).child(body))
            .children(size.map(|(width, height)| {
                div()
                    .flex()
                    .px(px(6.0))
                    .pb(px(4.0))
                    .text_color(theme.faint)
                    .child(format!("{width}×{height}"))
                    .child(div().flex_1())
                    .when(self.path.is_none(), |this| this.child(format!("{} open {}", icons::OPEN, icons::CLICK)))
            }))
    }
}

pub struct VideoPreview {
    path: PathBuf,
    video: Entity<VideoView>,
}

impl VideoPreview {
    fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let video = cx.new(|cx| VideoView::new(&path, None, cx));
        cx.observe(&video, |_, _, cx| cx.notify()).detach();
        VideoPreview { path, video }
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
            .child(header(&self.path, None, cx))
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
        let text: String = (1..=40).map(|line| format!("line {line}\n")).collect();
        let (first, lines) = excerpt(text.as_bytes(), Some(10)).unwrap();
        assert_eq!((first, lines.len(), lines[0].as_str()), (7, LINES, "line 7"));
        assert_eq!(excerpt(text.as_bytes(), None).unwrap().1[0], "line 1");
        assert_eq!(
            excerpt(text.as_bytes(), Some(39)).unwrap().1,
            vec!["line 36", "line 37", "line 38", "line 39", "line 40"]
        );
        assert_eq!(fit(960, 540), (480.0, 270.0));
        assert_eq!(fit(100, 50), (100.0, 50.0));
    }
}
