use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gpui::{Hsla, RenderImage, Rgba, SvgSize, size};
use image::{AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use merman::svg::{RenderError as SceneError, RenderResourcePolicy};
use merman::{MermaidConfig, OperationControl, RenderError, Renderer};
use ratex_layout::LayoutOptions;
use ratex_svg::SvgOptions;

use crate::theme::Theme;

const FILE: u64 = 32 * 1024 * 1024;
const MEMORY: u64 = 256 * 1024 * 1024;
const MOVING: usize = 128 * 1024 * 1024;
const STACK: usize = 32 * 1024 * 1024;
const LONGEST: usize = 50000;
const WIDEST: u32 = 2400;
const ALONE: u64 = 64 * 1024 * 1024;
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct Drawing {
    pub image: Arc<RenderImage>,
    pub width: f32,
    pub height: f32,
    pub depth: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Colors {
    dark: bool,
    text: [u8; 3],
    line: [u8; 3],
    background: [u8; 3],
    surface: [u8; 3],
    accent: [u8; 3],
    hues: [[u8; 3]; 8],
}

fn channels(color: Hsla) -> [u8; 3] {
    let Rgba { r, g, b, .. } = color.into();
    [r, g, b].map(|channel| (channel * 255.0).round() as u8)
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

impl Colors {
    pub fn of(theme: &Theme) -> Colors {
        Colors {
            dark: theme.dark,
            text: channels(theme.text),
            line: channels(theme.muted),
            background: channels(theme.background),
            surface: channels(theme.surface),
            accent: channels(theme.accent),
            hues: [
                theme.accent,
                theme.green,
                theme.yellow,
                theme.blue,
                theme.orange,
                theme.ansi[5].into(),
                theme.red,
                theme.ansi[6].into(),
            ]
            .map(channels),
        }
    }
}

fn guarded<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    let failed = "it could not be drawn";
    let worker = std::thread::Builder::new().stack_size(STACK).spawn(work).map_err(|_| failed)?;
    worker.join().map_err(|_| failed)?
}

fn vector(svg: &[u8]) -> Result<(Arc<RenderImage>, f32, f32), String> {
    let renderer = crate::fonts::svg_renderer();
    let parsed = renderer.parse_svg(svg).map_err(|error| error.to_string())?;
    let first = renderer.render_parsed(&parsed, 0.5).map_err(|error| error.to_string())?;
    let natural = first.size(0);
    let (width, height) = (natural.width.0.max(1), natural.height.0.max(1));
    let scale = (3200.0 / width.max(height) as f32).clamp(1.0, 4.0);
    let wanted = size((width as f32 * scale) as i32, (height as f32 * scale) as i32).map(Into::into);
    let image = renderer.render_parsed(&parsed, SvgSize::Size(wanted)).map_err(|error| error.to_string())?;
    Ok((image, width as f32, height as f32))
}

pub fn math(tex: String, display: bool, size: f32, colors: Colors) -> Result<Drawing, String> {
    if tex.len() > LONGEST {
        return Err("the formula is too long".into());
    }
    guarded(move || {
        let nodes = ratex_parser::parse(&tex).map_err(|error| error.message.to_lowercase())?;
        let [r, g, b] = colors.text.map(|channel| channel as f32 / 255.0);
        let style = if display { ratex_types::MathStyle::Display } else { ratex_types::MathStyle::Text };
        let options = LayoutOptions::default().with_style(style).with_color(ratex_types::Color::new(r, g, b, 1.0));
        let list = ratex_layout::to_display_list(&ratex_layout::layout(&nodes, &options));
        let em = size as f64 * 1.15;
        let options =
            SvgOptions { font_size: em, padding: 1.0, stroke_width: 1.0, embed_glyphs: true, ..SvgOptions::default() };
        let (image, _, _) = vector(ratex_svg::render_to_svg(&list, &options).as_bytes())?;
        let measure = |value: f64| (value * em) as f32;
        Ok(Drawing {
            image,
            width: measure(list.width) + 2.0,
            height: measure(list.height + list.depth) + 2.0,
            depth: measure(list.depth) + 1.0,
        })
    })
}

fn columns(text: &str) -> f64 {
    let wide = |c: char| matches!(c, '\u{1100}'..='\u{115f}' | '\u{2e80}'..='\u{a4cf}' | '\u{ac00}'..='\u{d7a3}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ff60}' | '\u{1f300}'..='\u{1faff}');
    text.chars().map(|c| if wide(c) { 2.0 } else { 1.0 }).sum()
}

fn palette(colors: Colors) -> serde_json::Value {
    let Colors { dark, text, line, background, surface, accent, hues } = colors;
    let mut variables = serde_json::json!({
        "darkMode": dark,
        "useGradient": false,
        "background": hex(background),
        "primaryColor": hex(surface),
        "primaryTextColor": hex(text),
        "primaryBorderColor": hex(accent),
        "secondaryColor": hex(surface),
        "secondaryTextColor": hex(text),
        "secondaryBorderColor": hex(line),
        "tertiaryColor": hex(background),
        "tertiaryTextColor": hex(text),
        "tertiaryBorderColor": hex(line),
        "lineColor": hex(line),
        "textColor": hex(text),
        "titleColor": hex(text),
        "noteBkgColor": hex(surface),
        "noteTextColor": hex(text),
        "noteBorderColor": hex(line),
        "edgeLabelBackground": hex(background),
        "clusterBkg": hex(background),
        "clusterBorder": hex(line),
        "pieTitleTextColor": hex(text),
        "pieLegendTextColor": hex(text),
        "pieSectionTextColor": hex(background),
        "pieStrokeColor": hex(background),
        "pieOuterStrokeColor": hex(background),
        "pieOpacity": "1",
    });
    for (index, hue) in hues.into_iter().enumerate() {
        variables[format!("pie{}", index + 1)] = hex(hue).into();
        variables[format!("git{index}")] = hex(hue).into();
        variables[format!("gitBranchLabel{index}")] = hex(background).into();
        variables[format!("cScale{index}")] = hex(hue).into();
        variables[format!("cScaleLabel{index}")] = hex(background).into();
    }
    serde_json::json!({
        "theme": "base",
        "fontFamily": format!("'{}'", crate::fonts::FAMILY),
        "themeVariables": variables,
    })
}

fn is_click(line: &str) -> bool {
    let mut words = line.split_whitespace();
    words.next() == Some("click")
        && words.next().is_some()
        && words.next().is_some_and(|word| word.starts_with('"') || matches!(word, "href" | "call"))
}

pub fn diagram(source: String, colors: Colors) -> Result<Drawing, String> {
    if source.len() > LONGEST {
        return Err("the diagram is too long".into());
    }
    guarded(move || {
        let renderer = Renderer::builder()
            .with_site_config(MermaidConfig::from_value(palette(colors)))
            .with_render_resource_policy(RenderResourcePolicy::interactive())
            .with_line_width_measurer(|text, style| Some(columns(text) * 0.6 * style.font_size))
            .build()
            .map_err(|error| error.to_string())?;
        let control = OperationControl::new().with_deadline(PATIENCE);
        let source: Vec<&str> = source.lines().filter(|line| !is_click(line)).collect();
        let drawing = renderer.render_svg_with(&source.join("\n"), renderer.default_svg_request(), control);
        let svg = drawing.map_err(|error| match error {
            RenderError::NoDiagram => "unknown kind of diagram".to_string(),
            RenderError::Cancelled(_) => "it takes too long to draw".to_string(),
            RenderError::Svg(SceneError::MissingCapability { .. }) => "it uses something Nucli cannot draw".to_string(),
            error => error.to_string(),
        })?;
        match self_contained(svg.svg()) {
            true => vector(svg.svg().as_bytes()).map(drawn),
            false => Err("the diagram loads other files".into()),
        }
    })
}

fn drawn((image, width, height): (Arc<RenderImage>, f32, f32)) -> Drawing {
    Drawing { image, width, height, depth: 0.0 }
}

fn self_contained(svg: &str) -> bool {
    let lower = svg.to_ascii_lowercase();
    let outside = |tag: &str| {
        tag.match_indices("href").any(|(at, _)| {
            let value = tag[at + 4..].trim_start().trim_start_matches('=').trim_start().trim_start_matches(['"', '\'']);
            !value.trim_start().starts_with("data:")
        })
    };
    !lower.contains("<!entity")
        && lower.split('<').all(|tag| {
            let name = tag.split(|c: char| c.is_whitespace() || matches!(c, '>' | '/')).next().unwrap_or_default();
            let name = name.rsplit(':').next().unwrap_or_default();
            !matches!(name, "image" | "feimage") || !outside(tag)
        })
}

fn shown(mut image: RgbaImage) -> Frame {
    for pixel in image.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Frame::new(image)
}

fn moving<'a>(decoder: impl AnimationDecoder<'a>, one: usize) -> Vec<Frame> {
    let mut frames = Vec::new();
    for frame in decoder.into_frames().map_while(Result::ok) {
        if (frames.len() + 1) * one > MOVING {
            frames.truncate(1);
            break;
        }
        let delay = frame.delay();
        frames.push(Frame::from_parts(shown(frame.into_buffer()).into_buffer(), 0, 0, delay));
    }
    frames
}

fn bad<T>(_: T) -> String {
    "the picture cannot be read".into()
}

fn decoder(bytes: &[u8]) -> Result<(Option<ImageFormat>, impl ImageDecoder + '_), String> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(bad)?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MEMORY);
    (limits.max_image_width, limits.max_image_height) = (Some(16384), Some(16384));
    reader.limits(limits);
    let format = reader.format();
    let decoder = reader.into_decoder().map_err(bad)?;
    match decoder.total_bytes() > MEMORY {
        true => Err("the picture is too large".into()),
        false => Ok((format, decoder)),
    }
}

fn upright(mut decoder: impl ImageDecoder) -> Result<DynamicImage, String> {
    let turned = decoder.orientation().map_err(bad)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(bad)?;
    image.apply_orientation(turned);
    Ok(image)
}

pub fn small(bytes: &[u8], width: u32, height: u32) -> Result<Arc<RenderImage>, String> {
    static LARGE: Mutex<()> = Mutex::new(());
    let decoder = decoder(bytes)?.1;
    let large = decoder.total_bytes() > ALONE;
    let _alone = large.then(|| LARGE.lock().unwrap_or_else(PoisonError::into_inner));
    let mut image = upright(decoder)?;
    if image.width() > width || image.height() > height {
        image = image.thumbnail(width, height);
    }
    Ok(Arc::new(RenderImage::new(vec![shown(image.into_rgba8())])))
}

fn bitmap(bytes: Vec<u8>) -> Result<Drawing, String> {
    let (format, decoder) = decoder(&bytes)?;
    let (width, height) = decoder.dimensions();
    let one = width as usize * height as usize * 4;
    let frames = match format {
        Some(ImageFormat::Gif) => {
            image::codecs::gif::GifDecoder::new(Cursor::new(&bytes)).map(|decoder| moving(decoder, one)).ok()
        }
        Some(ImageFormat::WebP) => image::codecs::webp::WebPDecoder::new(Cursor::new(&bytes))
            .ok()
            .filter(|decoder| decoder.has_animation())
            .map(|decoder| moving(decoder, one)),
        _ => None,
    };
    if let Some(frames) = frames.filter(|frames| !frames.is_empty()) {
        return Ok(drawn((Arc::new(RenderImage::new(frames)), width as f32, height as f32)));
    }
    let mut image = upright(decoder)?;
    let (width, height) = (image.width(), image.height());
    if width > WIDEST || height > WIDEST * 3 {
        image = image.thumbnail(WIDEST, WIDEST * 3);
    }
    let image = RenderImage::new(vec![shown(image.into_rgba8())]);
    Ok(drawn((Arc::new(image), width as f32, height as f32)))
}

pub fn still(image: RgbaImage) -> Drawing {
    let (width, height) = image.dimensions();
    drawn((Arc::new(RenderImage::new(vec![shown(image)])), width as f32, height as f32))
}

pub fn picture(path: &Path) -> Result<Drawing, String> {
    let meta = std::fs::metadata(path).map_err(|_| "not found")?;
    if !meta.is_file() {
        return Err("not a picture".into());
    }
    if meta.len() > FILE {
        return Err("the picture is too large".into());
    }
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let svg = path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("svg"));
    guarded(move || {
        if !svg {
            return bitmap(bytes);
        }
        let text = String::from_utf8_lossy(&bytes);
        match self_contained(&text) {
            true => vector(text.as_bytes()).map(drawn),
            false => Err("the picture loads other files".into()),
        }
    })
}
