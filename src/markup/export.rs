use std::borrow::Cow;
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Weak};

use gpui::{AssetSource, DevicePixels, RenderImage, SharedString, SvgRenderer, SvgSize, point, size};
use image::{RgbaImage, imageops};

use super::{Area, Form, LINE, Page, Shape, Spot, shapes};
use crate::messages::NOTE;
use crate::video::{self, Details, Edit, Layer};

const LARGEST: u32 = 2560;
const SMALLEST: f32 = 64.0;

pub enum Source {
    Picture(Arc<RenderImage>),
    Video(Details),
}

pub struct Job {
    pub path: PathBuf,
    pub page: Page,
    pub source: Source,
    pub percent: Weak<AtomicU32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Made {
    pub path: PathBuf,
    pub note: Option<String>,
}

struct Fonts;

impl AssetSource for Fonts {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(path.contains("IBMPlex").then(|| nucli_core::fonts::bundled().swap_remove(0)))
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

pub fn clock(seconds: f64) -> String {
    let tenths = (seconds * 10.0).round() as u64;
    let (hours, minutes, seconds) = (tenths / 36000, tenths / 600 % 60, tenths % 600);
    let rest = format!("{minutes:02}:{:02}.{}", seconds / 10, seconds % 10);
    match hours {
        0 => rest.strip_prefix('0').unwrap_or(&rest).to_string(),
        hours => format!("{hours}:{rest}"),
    }
}

fn escape(text: &str) -> String {
    let visible = text.chars().filter(|letter| !letter.is_control());
    visible.fold(String::new(), |mut out, letter| {
        match letter {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            letter => out.push(letter),
        }
        out
    })
}

fn svg(shapes: &[Shape], frame: Area) -> String {
    let (origin, area) = (frame.origin, frame.size);
    let mut out = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{0}" height="{1}" viewBox="{2} {3} {0} {1}" font-family="{4}">"#,
        area.width,
        area.height,
        origin.x,
        origin.y,
        crate::settings::FONT
    );
    let line = |spots: &[Spot]| spots.iter().map(|spot| format!("{},{} ", spot.x, spot.y)).collect::<String>();
    for shape in shapes {
        let _ = match shape {
            Shape::Fill(area, color) => write!(
                out,
                r##"<rect x="{}" y="{}" width="{}" height="{}" fill="#{color:06x}" shape-rendering="crispEdges"/>"##,
                area.origin.x, area.origin.y, area.size.width, area.size.height
            ),
            Shape::Line(spots, width, color) => write!(
                out,
                r##"<polyline points="{}" fill="none" stroke="#{color:06x}" stroke-width="{width}" stroke-linejoin="round"/>"##,
                line(spots)
            ),
            Shape::Triangle(corners, color) => {
                write!(out, r##"<polygon points="{}" fill="#{color:06x}"/>"##, line(corners))
            }
            Shape::Text { at, font, text, color } => write!(
                out,
                r##"<text x="{}" y="{}" font-size="{font}" fill="#{color:06x}" xml:space="preserve">{}</text>"##,
                at.x,
                at.y + font * (LINE / 2.0 + 0.35),
                escape(text)
            ),
        };
    }
    out + "</svg>"
}

pub fn render(mut image: RgbaImage) -> Arc<RenderImage> {
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(image)]))
}

fn straight(image: &RenderImage) -> Option<RgbaImage> {
    let size = image.size(0);
    let mut bytes = image.as_bytes(0)?.to_vec();
    for pixel in bytes.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, bytes)
}

fn draw(onto: &mut RgbaImage, shapes: &[Shape], frame: Area, renderer: &SvgRenderer) -> Option<()> {
    if shapes.is_empty() {
        return Some(());
    }
    let whole = size(DevicePixels(onto.width() as i32), DevicePixels(onto.height() as i32));
    let parsed = renderer.parse_svg(svg(shapes, frame).as_bytes()).ok()?;
    let layer = straight(&*renderer.render_parsed(&parsed, SvgSize::ExactSize(whole)).ok()?)?;
    imageops::overlay(onto, &layer, 0, 0);
    Some(())
}

fn fitted(image: RgbaImage, longest: u32) -> RgbaImage {
    let side = image.width().max(image.height());
    if side <= longest {
        return image;
    }
    let scale = longest as f32 / side as f32;
    let scaled = |side: u32| ((side as f32 * scale).round() as u32).max(1);
    imageops::resize(&image, scaled(image.width()), scaled(image.height()), imageops::FilterType::Triangle)
}

fn compose(
    picture: RgbaImage,
    natural: Spot,
    page: &Page,
    moment: Option<f64>,
    longest: u32,
    renderer: &SvgRenderer,
) -> Option<RgbaImage> {
    let frame = page.frame(natural);
    let (across, down) = (picture.width() as f32 / natural.x, picture.height() as f32 / natural.y);
    let (left, top) = ((frame.left() * across).round() as u32, (frame.top() * down).round() as u32);
    let width = ((frame.size.width * across).round() as u32).clamp(1, picture.width().saturating_sub(left).max(1));
    let height = ((frame.size.height * down).round() as u32).clamp(1, picture.height().saturating_sub(top).max(1));
    let mut cut = fitted(imageops::crop_imm(&picture, left, top, width, height).to_image(), longest);
    draw(&mut cut, &shapes(page, natural, moment, None), frame, renderer)?;
    Some(cut)
}

fn even(side: f32) -> u32 {
    ((side / 2.0).round() as u32).max(1) * 2
}

fn edit(page: &Page, details: Details, renderer: &SvgRenderer) -> Option<Edit> {
    let natural = point(details.width as f32, details.height as f32);
    let frame = page.frame(natural);
    let (longest, shortest) =
        (frame.size.width.max(frame.size.height), frame.size.width.min(frame.size.height).max(1.0));
    let scale = (SMALLEST / shortest).max(1.0).min(LARGEST as f32 / longest);
    let size = (even(frame.size.width * scale), even(frame.size.height * scale));
    let (across, down) = (size.0 as f32 / frame.size.width, size.1 as f32 / frame.size.height);
    let corner = ((frame.left() * across).round() as u32, (frame.top() * down).round() as u32);
    let whole = (
        ((natural.x * across).round() as u32).max(corner.0 + size.0),
        ((natural.y * down).round() as u32).max(corner.1 + size.1),
    );
    let cut = page.cut.unwrap_or((0.0, details.duration));
    let layer = |page: &Page, moment: f64| {
        let mut image = RgbaImage::new(size.0, size.1);
        draw(&mut image, &shapes(page, natural, Some(moment), None), frame, renderer)?;
        Some(image)
    };
    let (hides, marks) = (page.only(true), page.only(false));
    let cover = if hides.marks.is_empty() { None } else { Some(layer(&hides, cut.0)?) };
    let shown = page.spans(cut).into_iter();
    let layers = shown.map(|(from, to)| Some(Layer { from, to, image: layer(&marks, (from + to) / 2.0)? }));
    Some(Edit { cut, whole, corner, size, cover, layers: layers.collect::<Option<_>>()? })
}

fn note(page: &Page, duration: f64) -> Option<String> {
    let (from, to) = page.cut.unwrap_or((0.0, duration));
    let mut told = Vec::new();
    for (index, mark) in page.marks.iter().enumerate() {
        let Some(at) = mark.at.filter(|_| !mark.hides() && page.sends(mark)) else { continue };
        let number = page.number(index).unwrap_or_default();
        let name = match (&mark.form, mark.label.as_str()) {
            (Form::Pen(_), _) => "a drawn line".to_string(),
            (_, "") => number.to_string(),
            (Form::Text(_), label) => format!("\"{label}\""),
            (_, label) => format!("{number} \"{label}\""),
        };
        let last = (to - from - video::LAST_FRAME).max(0.0);
        told.push(((at - from).clamp(0.0, last), name));
    }
    told.sort_by(|one, other| one.0.total_cmp(&other.0));
    let marks: Vec<String> = told.into_iter().map(|(at, name)| format!("{name} at {}", clock(at))).collect();
    let mut parts = Vec::new();
    if !marks.is_empty() {
        parts.push(format!(" The user drew marks into it, each shows for about a second: {}.", marks.join(", ")));
    }
    if page.marks.iter().any(|mark| mark.hides()) {
        parts.push(" The user covered something with the grey pattern.".to_string());
    }
    let told = (!parts.is_empty()).then(|| format!("{NOTE}{} long.{}", clock(to - from), parts.concat()));
    told.map(|told| told.split_whitespace().collect::<Vec<_>>().join(" "))
}

pub fn run(job: Job) -> Result<Made, String> {
    if job.page == Page::default() {
        return Ok(Made { path: job.path, note: None });
    }
    let renderer = SvgRenderer::new(Arc::new(Fonts));
    let folder = std::env::temp_dir().join("nucli-paste").join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let stem = job.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let made = match &job.source {
        Source::Picture(picture) => {
            let file = folder.join(format!("{stem}-marked.png"));
            let marked = straight(picture).and_then(|picture| {
                let natural = point(picture.width() as f32, picture.height() as f32);
                compose(picture, natural, &job.page, None, LARGEST, &renderer)
            });
            let marked = marked.ok_or_else(|| "could not save the marked picture".to_string());
            marked.and_then(|marked| marked.save(&file).map_err(|error| error.to_string())).map(|_| (file, None))
        }
        Source::Video(details) => {
            let file = folder.join(format!("{stem}-marked.mp4"));
            let going = |part: f64| {
                let percent = (part.clamp(0.0, 1.0) * 100.0) as u32;
                job.percent.upgrade().map(|shared| shared.fetch_max(percent, Ordering::Relaxed)).is_some()
            };
            let edit = edit(&job.page, *details, &renderer).ok_or_else(|| "could not draw the marks".to_string());
            edit.and_then(|edit| video::make(&job.path, &edit, &file, &going))
                .map(|_| (file, note(&job.page, details.duration)))
        }
    };
    if made.is_err() {
        let _ = std::fs::remove_dir_all(&folder);
    }
    made.map(|(path, note)| Made { path, note })
}

#[cfg(test)]
mod tests {
    use gpui::bounds;

    use super::super::{COLORS, Form, Mark};
    use super::*;

    fn picture(width: u32, height: u32) -> Arc<RenderImage> {
        let pixels = RgbaImage::from_pixel(width, height, image::Rgba([10, 20, 30, 255]));
        Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]))
    }

    fn mark(form: Form, label: &str) -> Mark {
        Mark { form, color: COLORS[0], label: label.into(), at: None }
    }

    #[test]
    fn a_marked_copy_is_cropped_and_leaves_no_hidden_pixel() {
        let hidden = bounds(point(60.0, 60.0), size(40.0, 30.0));
        let boxed = bounds(point(120.0, 120.0), size(60.0, 40.0));
        let page = Page {
            marks: vec![mark(Form::Hide(hidden), ""), mark(Form::Box(boxed), "fix <this> & that")],
            crop: Some(bounds(point(50.0, 50.0), size(200.0, 150.0))),
            cut: None,
        };
        let path = PathBuf::from("/pictures/harbor.png");
        let job = |page: Page, source| Job { path: path.clone(), page, source, percent: Weak::new() };
        let made = run(job(page, Source::Picture(picture(400, 300)))).unwrap().path;
        assert!(made.ends_with("harbor-marked.png"));
        let copy = image::open(&made).unwrap().to_rgba8();
        assert_eq!(copy.dimensions(), (200, 150));
        for (x, y) in (10..50).flat_map(|x| (10..40).map(move |y| (x, y))) {
            assert_ne!(copy.get_pixel(x, y).0, [30, 20, 10, 255], "{x} {y}");
        }
        assert_eq!(copy.get_pixel(199, 0).0, [30, 20, 10, 255]);
        assert_eq!(copy.get_pixel(70, 90).0, [0xFF, 0x5F, 0x5F, 255]);
        let _ = std::fs::remove_dir_all(made.parent().unwrap());
        let untouched = run(job(Page::default(), Source::Picture(picture(4, 4)))).unwrap();
        assert_eq!(untouched, Made { path: path.clone(), note: None });
    }

    #[test]
    fn tells_an_agent_what_was_drawn_and_when() {
        let area = bounds(point(10.0, 10.0), size(40.0, 30.0));
        let at = |form: Form, label: &str, at: f64| Mark { at: Some(at), ..mark(form, label) };
        let marks = vec![
            at(Form::Box(area), "cut away", 0.5),
            at(Form::Box(area), "goes away too fast", 7.1),
            at(Form::Arrow(area.origin, area.center()), "", 4.0),
            at(Form::Text(area.origin), "why?", 2.2),
            at(Form::Pen(vec![area.origin, area.center()]), "", 5.0),
        ];
        let mut page = Page { marks, crop: None, cut: Some((2.5, 8.5)) };
        let told = "[nucli] Marked video, 0:06.0 long. The user drew marks into it, each shows for about a second: \"why?\" at 0:00.0, 2 at 0:01.5, a drawn line at 0:02.5, \
                    1 \"goes away too fast\" at 0:04.6.";
        assert_eq!(note(&page, 10.0).unwrap(), told);
        page.marks = vec![mark(Form::Hide(area), "")];
        assert_eq!(
            note(&page, 10.0).unwrap(),
            "[nucli] Marked video, 0:06.0 long. The user covered something with the grey pattern."
        );
        page.marks.clear();
        assert_eq!(note(&page, 10.0), None);
        assert_eq!((clock(7.24), clock(59.97), clock(3725.5)), ("0:07.2".into(), "1:00.0".into(), "1:02:05.5".into()));
    }

    #[test]
    fn a_made_video_has_even_sides_and_fits_the_cropped_part() {
        let renderer = SvgRenderer::new(Arc::new(Fonts));
        let details = Details { width: 3456, height: 2234, duration: 9.0, sound: crate::video::Sound::Silent };
        let sized = |crop: Option<Area>| edit(&Page { crop, ..Default::default() }, details, &renderer).unwrap();
        let whole = sized(None);
        assert_eq!(
            (whole.size, whole.corner, whole.whole, whole.cut),
            ((2560, 1654), (0, 0), (2560, 1654), (0.0, 9.0))
        );
        let part = sized(Some(bounds(point(3155.0, 1933.0), size(301.0, 301.0))));
        assert_eq!((part.size, part.corner), ((302, 302), (3165, 1939)));
        assert!(part.whole.0 >= part.corner.0 + part.size.0 && part.whole.1 >= part.corner.1 + part.size.1);
        assert_eq!(sized(Some(bounds(point(0.0, 0.0), size(80.0, 8.0)))).size, (640, 64));
    }
}
