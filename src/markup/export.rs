use std::borrow::Cow;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{AssetSource, DevicePixels, RenderImage, SharedString, SvgRenderer, SvgSize, bounds, point, size};
use image::{RgbaImage, imageops};

use super::{ADVANCE, Area, LINE, Page, Shape, Spot, shapes, tag};
use crate::video::{self, Details};

const LARGEST: u32 = 2560;
const SHEET: f32 = 1560.0;
const GAP: f32 = 8.0;
const TITLE: f32 = 20.0;
const FEWEST: usize = 4;
const MOST: usize = 12;
const DARK: u32 = 0x111111;
const LIGHT: u32 = 0xEEEEEE;

pub enum Source {
    Picture(Arc<RenderImage>),
    Video(Details),
}

pub struct Job {
    pub path: PathBuf,
    pub page: Page,
    pub source: Source,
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

pub fn times(cut: (f64, f64), duration: f64) -> Vec<f64> {
    let last = (duration - video::LAST_FRAME).max(0.0);
    let (from, to) = (cut.0.clamp(0.0, last), cut.1.clamp(0.0, last));
    let count = ((to - from).ceil() as usize + 1).clamp(FEWEST, MOST);
    (0..count).map(|index| from + (to - from) * index as f64 / (count - 1) as f64).collect()
}

fn columns(count: usize, aspect: f32) -> (usize, f32) {
    let wide = |columns: usize| {
        let rows = count.div_ceil(columns) as f32;
        let across = (SHEET - GAP * (columns - 1) as f32) / columns as f32;
        across.min((SHEET - GAP * (rows - 1.0)) / rows * aspect)
    };
    let best = (1..=count).max_by(|one, other| wide(*one).total_cmp(&wide(*other))).unwrap_or(1);
    (best, wide(best))
}

fn titled(image: &RgbaImage, title: &str, renderer: &SvgRenderer) -> Option<RgbaImage> {
    let font = TITLE.min(image.width() as f32 / (title.chars().count() as f32 + 2.0) / ADVANCE).max(8.0);
    let height = (font * (LINE + 0.6)).ceil();
    let mut out = blank(image.width(), image.height() + height as u32);
    imageops::replace(&mut out, image, 0, height as i64);
    let text = Shape::Text { at: point(font * 0.5, font * 0.3), font, text: title.into(), color: LIGHT };
    let whole = size(out.width() as f32, out.height() as f32);
    draw(&mut out, &[text], bounds(point(0.0, 0.0), whole), renderer)?;
    Some(out)
}

fn blank(width: u32, height: u32) -> RgbaImage {
    let [_, red, green, blue] = DARK.to_be_bytes();
    RgbaImage::from_pixel(width, height, image::Rgba([red, green, blue, 255]))
}

fn sheet(stills: &[(f64, RgbaImage)], title: &str, renderer: &SvgRenderer) -> Option<RgbaImage> {
    let (width, height) = stills.first()?.1.dimensions();
    let aspect = width as f32 / height as f32;
    let (columns, across) = columns(stills.len(), aspect);
    let across = across.min(width as f32).max(1.0).floor();
    let down = (across / aspect).floor().max(1.0);
    let rows = stills.len().div_ceil(columns);
    let side = |count: usize, cell: f32| (count as f32 * (cell + GAP) - GAP) as u32;
    let mut out = blank(side(columns, across), side(rows, down));
    let font = (across / 24.0).clamp(12.0, TITLE);
    let mut tags = Vec::new();
    for (index, (time, still)) in stills.iter().enumerate() {
        let left = (index % columns) as f32 * (across + GAP);
        let top = (index / columns) as f32 * (down + GAP);
        let small = imageops::resize(still, across as u32, down as u32, imageops::FilterType::Triangle);
        imageops::replace(&mut out, &small, left as i64, top as i64);
        let text = clock(*time);
        let area = size((text.len() as f32 * ADVANCE + 0.8) * font, LINE * font);
        tags.extend(tag(bounds(point(left, top + down - area.height), area), &[text], font, LIGHT));
    }
    let whole = size(out.width() as f32, out.height() as f32);
    draw(&mut out, &tags, bounds(point(0.0, 0.0), whole), renderer)?;
    titled(&out, title, renderer)
}

fn video(
    path: &Path,
    page: &Page,
    details: Details,
    renderer: &SvgRenderer,
) -> Result<Vec<(String, RgbaImage)>, String> {
    let failed = || "could not read the video".to_string();
    let natural = point(details.width as f32, details.height as f32);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let cut = page.cut.unwrap_or((0.0, details.duration));
    let read = |times: &[f64], moments: bool, longest: u32| -> Vec<(f64, RgbaImage)> {
        let stills = video::stills(path, times, LARGEST);
        let marked = |(time, still): (&f64, Option<RgbaImage>)| {
            let moment = if moments { *time } else { f64::NEG_INFINITY };
            Some((*time, compose(still?, natural, page, Some(moment), longest, renderer)?))
        };
        times.iter().zip(stills).filter_map(marked).collect()
    };
    let stills = read(&times(cut, details.duration), false, SHEET as u32);
    let title =
        format!("{name}  {} to {} of {}, {} stills", clock(cut.0), clock(cut.1), clock(details.duration), stills.len());
    let mut images = vec![("stills".to_string(), sheet(&stills, &title, renderer).ok_or_else(failed)?)];
    let moments = page.moments();
    let marked = read(&moments, true, LARGEST);
    if marked.len() < moments.len() {
        return Err(failed());
    }
    for (time, image) in marked {
        let title = format!("{name} at {}", clock(time));
        let at = clock(time).replace([':', '.'], "-");
        images.push((format!("at-{at}"), titled(&image, &title, renderer).ok_or_else(failed)?));
    }
    Ok(images)
}

pub fn run(job: Job) -> Result<Vec<PathBuf>, String> {
    let renderer = SvgRenderer::new(Arc::new(Fonts));
    let images = match &job.source {
        Source::Picture(_) if job.page == Page::default() => return Ok(vec![job.path]),
        Source::Picture(picture) => {
            let marked = straight(picture).and_then(|picture| {
                let natural = point(picture.width() as f32, picture.height() as f32);
                compose(picture, natural, &job.page, None, LARGEST, &renderer)
            });
            vec![("marked".to_string(), marked.ok_or("could not save the marked picture")?)]
        }
        Source::Video(details) => video(&job.path, &job.page, *details, &renderer)?,
    };
    let folder = std::env::temp_dir().join("nucli-paste").join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let stem = job.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    images
        .into_iter()
        .map(|(name, image)| {
            let file = folder.join(format!("{stem}-{name}.png"));
            image.save(&file).map_err(|error| error.to_string())?;
            Ok(file)
        })
        .collect()
}

#[cfg(test)]
mod tests {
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
        let files = run(Job { path: path.clone(), page, source: Source::Picture(picture(400, 300)) }).unwrap();
        assert_eq!(files.len(), 1);
        assert!(files[0].ends_with("harbor-marked.png"));
        let copy = image::open(&files[0]).unwrap().to_rgba8();
        assert_eq!(copy.dimensions(), (200, 150));
        for (x, y) in (10..50).flat_map(|x| (10..40).map(move |y| (x, y))) {
            assert_ne!(copy.get_pixel(x, y).0, [30, 20, 10, 255], "{x} {y}");
        }
        assert_eq!(copy.get_pixel(199, 0).0, [30, 20, 10, 255]);
        assert_eq!(copy.get_pixel(70, 90).0, [0xFF, 0x5F, 0x5F, 255]);
        let _ = std::fs::remove_dir_all(files[0].parent().unwrap());
        let untouched = run(Job { path: path.clone(), page: Page::default(), source: Source::Picture(picture(4, 4)) });
        assert_eq!(untouched.unwrap(), [path]);
    }

    #[test]
    fn spreads_stills_over_the_cut_part() {
        assert_eq!(times((5.0, 9.0), 10.0), [5.0, 6.0, 7.0, 8.0, 9.0]);
        assert_eq!(times((0.0, 0.3), 10.0).len(), FEWEST);
        let long = times((0.0, 600.0), 600.0);
        assert_eq!((long.len(), long[MOST - 1]), (MOST, 599.9));
        assert_eq!((clock(7.24), clock(59.97), clock(3725.5)), ("0:07.2".into(), "1:00.0".into(), "1:02:05.5".into()));
        assert_eq!(columns(4, 1.6).0, 2);
        assert_eq!(columns(3, 0.5).0, 3);
    }

    #[test]
    fn reads_the_stills_of_a_real_video() {
        let Some(path) = std::env::var_os("NUCLI_TEST_VIDEO").map(PathBuf::from) else { return };
        let text = std::env::var("NUCLI_TEST_VIDEO_SIZE").unwrap_or_default();
        let numbers: Vec<f64> = text.split_whitespace().filter_map(|part| part.parse().ok()).collect();
        let [width, height, duration] = numbers[..] else { return };
        let (width, height) = (width as u32, height as u32);
        let details = Details { width, height, duration, sound: crate::video::Sound::Silent };
        let boxed = bounds(point(width as f32 * 0.6, 20.0), size(width as f32 * 0.3, 60.0));
        let marks = vec![Mark { at: Some(duration / 2.0), ..mark(Form::Box(boxed), "look here") }];
        let page = Page { marks, crop: None, cut: Some((duration * 0.4, duration * 0.8)) };
        let files = run(Job { path, page, source: Source::Video(details) }).unwrap();
        assert_eq!(files.len(), 2);
        eprintln!("{files:?}");
    }
}
