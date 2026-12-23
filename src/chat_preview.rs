use std::io::BufRead;
use std::path::{Path, PathBuf};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyView, App, AppContext, Context, InteractiveElement, IntoElement, ObjectFit, ParentElement, Render, Styled,
    StyledImage, Window, div, img, px,
};

use crate::chat_text::{Code, Paint, Runs, Tabs, code_tokens, colored};
use crate::messages::Picture;
use crate::{icons, ui};

const LINES: usize = 16;
const BEFORE: usize = 3;
const IMAGE_WIDTH: f32 = 480.0;
const IMAGE_HEIGHT: f32 = 360.0;

pub fn file(path: PathBuf, line: Option<usize>, cx: &mut App) -> AnyView {
    if crate::editor::is_image(&path) {
        return image(path, cx);
    }
    cx.new(|cx: &mut Context<FilePreview>| {
        let (target, at) = (path.clone(), line);
        cx.spawn(async move |this, cx| {
            let read = cx.background_executor().spawn(async move { excerpt(&target, at) }).await;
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
    cx.new(|cx: &mut Context<ImagePreview>| {
        let target = path.clone();
        cx.spawn(async move |this, cx| {
            let picture = cx.background_executor().spawn(async move { crate::messages::picture_file(&target) }).await;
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

pub fn picture(picture: Picture, cx: &mut App) -> AnyView {
    cx.new(|_| ImagePreview { path: None, picture: Some(Some(picture)) }).into()
}

fn excerpt(path: &Path, line: Option<usize>) -> Option<(usize, Vec<String>)> {
    let first = line.map_or(1, |line| line.saturating_sub(BEFORE).max(1));
    let reader = std::io::BufReader::new(std::fs::File::open(path).ok()?);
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
    lines: Option<Option<(usize, Vec<String>)>>,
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
            None => vec![div().px(px(6.0)).text_color(theme.faint).child("reading…")],
            Some(None) => vec![div().px(px(6.0)).text_color(theme.faint).child("not a text file")],
            Some(Some((_, lines))) if lines.is_empty() => {
                vec![div().px(px(6.0)).text_color(theme.faint).child("empty")]
            }
            Some(Some((first, lines))) => {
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
    picture: Option<Option<Picture>>,
}

impl Render for ImagePreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ui::theme(cx);
        let body = match &self.picture {
            Some(Some(picture)) => {
                let (width, height) = fit(picture.width, picture.height);
                img(picture.image.clone()).w(px(width)).h(px(height)).object_fit(ObjectFit::Contain).into_any_element()
            }
            Some(None) => div().text_color(theme.faint).child("not an image").into_any_element(),
            None => div().w(px(IMAGE_WIDTH)).h(px(IMAGE_HEIGHT)).into_any_element(),
        };
        let size = self.picture.as_ref().and_then(Option::as_ref).map(|picture| (picture.width, picture.height));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_lines_around_a_line() {
        let path = std::env::temp_dir().join(format!("nucli-preview-{}.txt", std::process::id()));
        let text: String = (1..=40).map(|line| format!("line {line}\n")).collect();
        std::fs::write(&path, text).unwrap();
        let (first, lines) = excerpt(&path, Some(10)).unwrap();
        assert_eq!((first, lines.len(), lines[0].as_str()), (7, LINES, "line 7"));
        assert_eq!(excerpt(&path, None).unwrap().1[0], "line 1");
        assert_eq!(excerpt(&path, Some(39)).unwrap().1, vec!["line 36", "line 37", "line 38", "line 39", "line 40"]);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(fit(960, 540), (480.0, 270.0));
        assert_eq!(fit(100, 50), (100.0, 50.0));
    }
}
