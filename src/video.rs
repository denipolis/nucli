use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, Bounds, Pixels, RenderImage, Window};
use image::{ImageResult, RgbaImage, codecs::png::PngEncoder};

mod ffmpeg;
#[cfg(target_os = "macos")]
mod native;

const EXTENSIONS: [&str; 4] = ["mp4", "mov", "m4v", "webm"];
pub const LAST_FRAME: f64 = 0.1;
const MADE_RATE: i32 = 30;
const STOPPED: &str = "stopped";
const NOT_MADE: &str = "could not make the marked video";

pub fn is_video(path: &Path) -> bool {
    let extension = path.extension().map(|ext| ext.to_string_lossy().to_lowercase()).unwrap_or_default();
    EXTENSIONS.contains(&extension.as_str())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sound {
    Plays,
    Silent,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Details {
    pub width: u32,
    pub height: u32,
    pub duration: f64,
    pub sound: Sound,
}

#[derive(Clone)]
pub enum Picture {
    Pixels(Arc<RenderImage>),
    #[cfg(target_os = "macos")]
    Surface(objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>),
}

impl Picture {
    pub fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        match self {
            Picture::Pixels(image) => {
                let _ = window.paint_image(bounds, bounds, Default::default(), image.clone(), 0, false);
            }
            #[cfg(target_os = "macos")]
            Picture::Surface(buffer) => window.paint_surface(bounds, buffer.clone()),
        }
    }
}

trait Clip {
    fn details(&self) -> Option<Details>;
    fn next(&mut self) -> Result<Option<Picture>, String>;
    fn waiting(&self) -> bool;
    fn time(&self) -> f64;
    fn playing(&self) -> bool;
    fn play(&mut self);
    fn pause(&mut self);
    fn seek(&mut self, time: f64);
    fn mute(&mut self, _: bool) {}
}

#[cfg(target_os = "macos")]
fn native(path: &Path) -> Option<Box<dyn Clip>> {
    native::Clip::open(path).map(|clip| Box::new(clip) as Box<dyn Clip>)
}

#[cfg(not(target_os = "macos"))]
fn native(_: &Path) -> Option<Box<dyn Clip>> {
    None
}

pub fn stills(path: &Path, times: &[f64], longest: u32) -> Vec<Option<RgbaImage>> {
    #[cfg(target_os = "macos")]
    if let Some(stills) = native::stills(path, times, longest) {
        return stills;
    }
    ffmpeg::stills(path, times, longest)
}

pub fn save_png(image: &RgbaImage, path: &Path) -> ImageResult<()> {
    let mut file = BufWriter::new(File::create(path)?);
    image.write_with_encoder(PngEncoder::new(&mut file))?;
    Ok(file.flush()?)
}

pub struct Layer {
    pub from: f64,
    pub to: f64,
    pub image: RgbaImage,
}

pub struct Edit {
    pub cut: (f64, f64),
    pub whole: (u32, u32),
    pub corner: (u32, u32),
    pub size: (u32, u32),
    pub cover: Option<RgbaImage>,
    pub layers: Vec<Layer>,
}

pub fn make(path: &Path, edit: &Edit, out: &Path, going: &dyn Fn(f64) -> bool) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    match native::make(path, edit, out, going) {
        Err(_) if going(0.0) => {
            let _ = std::fs::remove_file(out);
        }
        made => return made,
    }
    ffmpeg::make(path, edit, out, going)
}

pub struct Player {
    path: PathBuf,
    clip: Box<dyn Clip>,
    fallback: bool,
    muted: bool,
    pub picture: Option<Picture>,
    pub error: Option<String>,
}

impl Player {
    pub fn open(path: &Path) -> Self {
        let native = native(path);
        Player {
            path: path.to_path_buf(),
            fallback: native.is_none(),
            clip: native.unwrap_or_else(|| Box::new(ffmpeg::Clip::open(path))),
            muted: false,
            picture: None,
            error: None,
        }
    }

    pub fn poll(&mut self, window: &mut Window) -> bool {
        if self.error.is_some() {
            return false;
        }
        match self.clip.next() {
            Ok(None) => false,
            Ok(Some(picture)) => {
                if let Some(Picture::Pixels(old)) = self.picture.replace(picture) {
                    let _ = window.drop_image(old);
                }
                true
            }
            Err(_) if !self.fallback => {
                self.fallback = true;
                self.clip = Box::new(ffmpeg::Clip::open(&self.path));
                true
            }
            Err(reason) => {
                self.error = Some(reason);
                true
            }
        }
    }

    pub fn details(&self) -> Option<Details> {
        self.clip.details()
    }

    pub fn busy(&self) -> bool {
        self.error.is_none() && (self.clip.waiting() || self.clip.playing())
    }

    pub fn time(&self) -> f64 {
        self.clip.time()
    }

    pub fn playing(&self) -> bool {
        self.error.is_none() && self.clip.playing()
    }

    pub fn play(&mut self) {
        let Some(details) = self.details() else { return };
        if self.time() >= details.duration - LAST_FRAME {
            self.clip.seek(0.0);
        }
        self.clip.play();
    }

    pub fn pause(&mut self) {
        self.clip.pause();
    }

    pub fn seek(&mut self, time: f64) {
        let Some(details) = self.details() else { return };
        self.clip.seek(time.clamp(0.0, (details.duration - LAST_FRAME).max(0.0)));
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    pub fn toggle_sound(&mut self) {
        self.muted = !self.muted;
        self.clip.mute(self.muted);
    }

    pub fn release(&mut self, cx: &mut App) {
        if let Some(Picture::Pixels(image)) = self.picture.take() {
            cx.drop_image(image, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::process::Command;

    use super::*;

    type Make = fn(&Path, &Edit, &Path, &dyn Fn(f64) -> bool) -> Result<(), String>;

    fn picture(size: (u32, u32), area: (u32, u32, u32, u32), color: [u8; 4]) -> RgbaImage {
        let inside = |x, y| (area.0..area.2).contains(&x) && (area.1..area.3).contains(&y);
        RgbaImage::from_fn(size.0, size.1, |x, y| image::Rgba(if inside(x, y) { color } else { [0; 4] }))
    }

    #[test]
    fn makes_a_cut_and_cropped_video_that_is_covered_in_every_frame() {
        let ffmpeg = |args: &str| {
            let mut command = Command::new("ffmpeg");
            command.args(["-v", "error", "-y"]).args(args.split_whitespace());
            command
        };
        let folder = std::env::temp_dir().join("nucli-tests").join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&folder).unwrap();
        let (source, lying, turned) = (folder.join("harbor.mp4"), folder.join("lying.mp4"), folder.join("turned.mp4"));
        let filmed = |turn: &str, out: &Path| {
            let filter = format!(
                "-f lavfi -i color=0x00c000:s=320x200:r=10:d=4 -f lavfi -i sine=d=4 -metadata title=secret \
                 -vf drawbox=280:0:40:200:0x0000c0:fill{turn},scale=out_color_matrix=bt709 \
                 -colorspace bt709 -color_primaries bt709 -color_trc bt709"
            );
            ffmpeg(&filter).arg(out).status().is_ok_and(|status| status.success())
        };
        if !filmed("", &source) || !filmed(",transpose=1", &lying) {
            return;
        }
        let mut turn = ffmpeg("-display_rotation 90 -i");
        turn.arg(&lying).args(["-an", "-c", "copy"]).arg(&turned);
        assert!(turn.status().unwrap().success());
        let size = (200, 120);
        let edit = Edit {
            cut: (1.0, 3.0),
            whole: (320, 200),
            corner: (100, 60),
            size,
            cover: Some(picture(size, (0, 0, 60, 40), [200, 200, 200, 255])),
            layers: vec![Layer { from: 1.5, to: 2.0, image: picture(size, (100, 60, 200, 120), [255, 0, 0, 255]) }],
        };
        let makers: Vec<Make> = vec![
            ffmpeg::make,
            #[cfg(target_os = "macos")]
            native::make,
        ];
        let runs = makers.into_iter().flat_map(|make| [(make, &source), (make, &turned)]);
        for (index, (make, source)) in runs.enumerate() {
            let out = folder.join(format!("{index}.mp4"));
            make(source, &edit, &out, &|_| true).unwrap();
            let mut pixels = Vec::new();
            let mut read = Command::new("ffmpeg");
            read.args(["-v", "error", "-ignore_editlist", "1", "-i"]).arg(&out);
            let mut child = read
                .args(["-an", "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            child.stdout.take().unwrap().read_to_end(&mut pixels).unwrap();
            child.wait().unwrap();
            let frames = pixels.as_chunks::<{ 200 * 120 * 3 }>().0;
            assert!((59..=61).contains(&frames.len()), "{index}: {}", frames.len());
            for (number, frame) in frames.iter().enumerate() {
                let near = |x: usize, y: usize, wanted: [u8; 3]| {
                    let at = (y * 200 + x) * 3;
                    frame[at..at + 3].iter().zip(wanted).all(|(one, other)| one.abs_diff(other) < 24)
                };
                let covered = (2..58).step_by(4).all(|x| (2..38).step_by(4).all(|y| near(x, y, [200; 3])));
                assert!(covered, "{index}: frame {number} is not covered");
                let at = (20 * 200 + 90) * 3;
                assert!(near(90, 20, [0, 192, 0]), "{index}: frame {number} {:?}", &frame[at..at + 3]);
                assert!(near(194, 20, [0, 0, 192]), "{index}: frame {number} is turned");
                if !matches!(number, 14..=16 | 29..=31) {
                    let marked = (15..30).contains(&number);
                    assert_eq!(near(150, 90, [255, 0, 0]), marked, "{index}: frame {number}");
                }
            }
            let mut probe = Command::new("ffprobe");
            probe.args(["-v", "error", "-show_entries", "format=duration:format_tags:stream=codec_type,codec_name"]);
            let told = String::from_utf8(probe.arg(&out).output().unwrap().stdout).unwrap();
            assert_eq!(told.contains("codec_name=aac"), source != &turned, "{told}");
            assert!(!told.contains("secret"), "{told}");
            let duration = told.lines().find_map(|line| line.strip_prefix("duration=")).unwrap();
            assert!((duration.parse::<f64>().unwrap() - 2.0).abs() < 0.1, "{duration}");
            assert_eq!(
                make(source, &edit, &folder.join(format!("stopped-{index}.mp4")), &|_| false),
                Err(STOPPED.into())
            );
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn knows_videos_by_their_extension() {
        assert!(is_video(Path::new("/tmp/Harbor Tour.MP4")) && is_video(Path::new("clip.webm")));
        assert!(!is_video(Path::new("mp4")) && !is_video(Path::new("clip.png")));
    }
}
