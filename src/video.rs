use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, Bounds, Pixels, RenderImage, Window};
use image::RgbaImage;

mod ffmpeg;
#[cfg(target_os = "macos")]
mod native;

const EXTENSIONS: [&str; 4] = ["mp4", "mov", "m4v", "webm"];
pub const LAST_FRAME: f64 = 0.1;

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
    use super::*;

    #[test]
    fn knows_videos_by_their_extension() {
        assert!(is_video(Path::new("/tmp/Harbor Tour.MP4")) && is_video(Path::new("clip.webm")));
        assert!(!is_video(Path::new("mp4")) && !is_video(Path::new("clip.png")));
    }
}
