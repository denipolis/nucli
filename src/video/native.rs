use std::path::Path;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker};
use objc2_av_foundation::*;
use objc2_core_foundation::{CGAffineTransform, CGPoint, CGRect, CGSize};
use objc2_core_graphics::*;
use objc2_core_media::CMTime;
use objc2_core_video::{kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};

use super::{Details, Picture, Sound};

const SCALE: i32 = 60000;
const SETTLE: Duration = Duration::from_secs(1);

pub struct Clip {
    player: Retained<AVPlayer>,
    item: Retained<AVPlayerItem>,
    output: Retained<AVPlayerItemVideoOutput>,
    details: Option<Details>,
    target: Option<(f64, Instant)>,
}

fn output() -> Option<Retained<AVPlayerItemVideoOutput>> {
    unsafe {
        let colors = NSDictionary::<NSString, NSString>::from_slices(
            &[AVVideoColorPrimariesKey?, AVVideoTransferFunctionKey?, AVVideoYCbCrMatrixKey?],
            &[
                AVVideoColorPrimaries_ITU_R_709_2?,
                AVVideoTransferFunction_ITU_R_709_2?,
                AVVideoYCbCrMatrix_ITU_R_601_4?,
            ],
        );
        let format = NSNumber::new_u32(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange);
        let format_key: &NSString = &*(kCVPixelBufferPixelFormatTypeKey as *const _ as *const NSString);
        let settings = NSDictionary::<NSString, AnyObject>::from_slices(
            &[format_key, AVVideoColorPropertiesKey?],
            &[format.as_ref(), colors.as_ref()],
        );
        Some(AVPlayerItemVideoOutput::initWithOutputSettings(AVPlayerItemVideoOutput::alloc(), Some(&settings)))
    }
}

fn upright(transform: CGAffineTransform) -> bool {
    transform.a == 1.0 && transform.b == 0.0 && transform.c == 0.0 && transform.d == 1.0
}

fn asset(path: &Path) -> Option<Retained<AVURLAsset>> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?));
    let forbid = NSNumber::new_usize(AVAssetReferenceRestrictions::ForbidAll.0);
    unsafe {
        let options =
            NSDictionary::<NSString, AnyObject>::from_slices(&[AVURLAssetReferenceRestrictionsKey], &[forbid.as_ref()]);
        Some(AVURLAsset::URLAssetWithURL_options(&url, Some(&options)))
    }
}

fn pixels(still: &CGImage) -> Option<image::RgbaImage> {
    let (width, height) = (CGImage::width(Some(still)), CGImage::height(Some(still)));
    let mut pixels = image::RgbaImage::new(width as u32, height as u32);
    let whole =
        CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: width as f64, height: height as f64 } };
    unsafe {
        let colors = CGColorSpace::with_name(Some(kCGColorSpaceSRGB))?;
        let context = CGBitmapContextCreate(
            pixels.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            Some(&colors),
            CGImageAlphaInfo::PremultipliedLast.0,
        )?;
        CGContext::draw_image(Some(&context), whole, Some(still));
    }
    Some(pixels)
}

#[allow(deprecated)]
pub fn stills(path: &Path, times: &[f64], longest: u32) -> Option<Vec<Option<image::RgbaImage>>> {
    let generator = unsafe { AVAssetImageGenerator::assetImageGeneratorWithAsset(&*asset(path)?) };
    let side = longest as f64;
    unsafe {
        generator.setAppliesPreferredTrackTransform(true);
        generator.setMaximumSize(CGSize { width: side, height: side });
        let none = CMTime::with_seconds(0.0, SCALE);
        generator.setRequestedTimeToleranceBefore(none);
        generator.setRequestedTimeToleranceAfter(none);
    }
    let still = |time: &f64| {
        let time = unsafe { CMTime::with_seconds(*time, SCALE) };
        let still = unsafe { generator.copyCGImageAtTime_actualTime_error(time, std::ptr::null_mut()) };
        pixels(&*still.ok()?)
    };
    let stills: Vec<_> = times.iter().map(still).collect();
    stills.iter().any(Option::is_some).then_some(stills)
}

impl Clip {
    pub fn open(path: &Path) -> Option<Self> {
        let main = MainThreadMarker::new()?;
        let asset = asset(path)?;
        unsafe {
            let item = AVPlayerItem::playerItemWithAsset(&asset, main);
            let output = output()?;
            item.addOutput(&output);
            let player = AVPlayer::playerWithPlayerItem(Some(&item), main);
            player.setActionAtItemEnd(AVPlayerActionAtItemEnd::Pause);
            Some(Clip { player, item, output, details: None, target: None })
        }
    }

    #[allow(deprecated)]
    fn read(&mut self) -> Result<(), String> {
        let failed = || "could not play video".to_string();
        unsafe {
            match self.item.status() {
                AVPlayerItemStatus::Failed => return Err(failed()),
                AVPlayerItemStatus::ReadyToPlay => {}
                _ => return Ok(()),
            }
            let asset = self.item.asset();
            let tracks = |kind: Option<&AVMediaType>| kind.map(|kind| asset.tracksWithMediaType(kind));
            let video = tracks(AVMediaTypeVideo).and_then(|tracks| tracks.firstObject()).ok_or_else(failed)?;
            if !video.isDecodable() {
                return Err(failed());
            }
            if !upright(video.preferredTransform()) {
                self.item.setVideoComposition(Some(&AVVideoComposition::videoCompositionWithPropertiesOfAsset(&asset)));
            }
            let size = self.item.presentationSize();
            let duration = self.item.duration().seconds();
            if size.width < 1.0 || size.height < 1.0 || !duration.is_finite() || duration <= 0.0 {
                return Err(failed());
            }
            let sound = tracks(AVMediaTypeAudio).is_some_and(|tracks| !tracks.is_empty());
            self.details = Some(Details {
                width: size.width.round() as u32,
                height: size.height.round() as u32,
                duration,
                sound: if sound { Sound::Plays } else { Sound::Silent },
            });
            self.target = Some((0.0, Instant::now()));
        }
        Ok(())
    }
}

impl super::Clip for Clip {
    fn details(&self) -> Option<Details> {
        self.details
    }

    fn next(&mut self) -> Result<Option<Picture>, String> {
        if self.details.is_none() {
            self.read()?;
        }
        unsafe {
            let time = self.player.currentTime();
            if !self.output.hasNewPixelBufferForItemTime(time) {
                return Ok(None);
            }
            let buffer = self.output.copyPixelBufferForItemTime_itemTimeForDisplay(time, std::ptr::null_mut());
            if buffer.is_some() {
                self.target = None;
            }
            Ok(buffer.map(|buffer| Picture::Surface(buffer.into())))
        }
    }

    fn waiting(&self) -> bool {
        self.details.is_none() || self.target.is_some_and(|(_, since)| since.elapsed() < SETTLE)
    }

    fn time(&self) -> f64 {
        let duration = self.details.map_or(0.0, |details| details.duration);
        let time = match self.target {
            Some((time, since)) if since.elapsed() < SETTLE => time,
            _ => unsafe { self.player.currentTime().seconds() },
        };
        if time.is_finite() { time.clamp(0.0, duration) } else { 0.0 }
    }

    fn playing(&self) -> bool {
        unsafe { self.player.rate() != 0.0 }
    }

    fn play(&mut self) {
        unsafe { self.player.play() }
    }

    fn pause(&mut self) {
        unsafe { self.player.pause() }
    }

    fn seek(&mut self, time: f64) {
        self.target = Some((time, Instant::now()));
        unsafe {
            let exact = CMTime::with_seconds(0.0, SCALE);
            let time = CMTime::with_seconds(time, SCALE);
            self.player.seekToTime_toleranceBefore_toleranceAfter(time, exact, exact);
        }
    }

    fn mute(&mut self, muted: bool) {
        unsafe { self.player.setMuted(muted) }
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        unsafe { self.player.pause() }
    }
}
