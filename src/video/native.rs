use std::path::Path;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker};
use objc2_av_foundation::*;
use objc2_core_foundation::{CFRetained, CGAffineTransform, CGPoint, CGRect, CGSize};
use objc2_core_graphics::*;
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeRange};
use objc2_core_video::*;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSURL};

use super::{Details, Edit, Layer, MADE_RATE, NOT_MADE, Picture, STOPPED, Sound};

const SCALE: i32 = 60000;
const PCM: u32 = u32::from_be_bytes(*b"lpcm");
const AAC: u32 = u32::from_be_bytes(*b"aac ");
const SOUND_RATE: f64 = 48000.0;
const NAP: Duration = Duration::from_millis(2);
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

struct Run {
    left: usize,
    top: usize,
    pixels: Vec<[u8; 4]>,
    solid: bool,
}

struct Stamp {
    from: f64,
    to: f64,
    runs: Vec<Run>,
}

impl Stamp {
    fn new(from: f64, to: f64, image: &image::RgbaImage) -> Self {
        let mut runs: Vec<Run> = Vec::new();
        for (x, y, pixel) in image.enumerate_pixels() {
            let [red, green, blue, alpha] = pixel.0;
            if alpha == 0 {
                continue;
            }
            let (x, y) = (x as usize, y as usize);
            let joins =
                |run: &&mut Run| run.top == y && run.left + run.pixels.len() == x && run.solid == (alpha == 255);
            match runs.last_mut().filter(joins) {
                Some(run) => run.pixels.push([blue, green, red, alpha]),
                None => {
                    runs.push(Run { left: x, top: y, pixels: vec![[blue, green, red, alpha]], solid: alpha == 255 })
                }
            }
        }
        Stamp { from, to, runs }
    }

    fn press(&self, rows: &mut [u8], stride: usize) {
        for run in &self.runs {
            let start = run.top * stride + run.left * 4;
            let under = &mut rows[start..start + run.pixels.len() * 4];
            if run.solid {
                under.copy_from_slice(run.pixels.as_flattened());
                continue;
            }
            for (under, over) in under.as_chunks_mut::<4>().0.iter_mut().zip(&run.pixels) {
                let alpha = over[3] as u32;
                for (under, over) in under.iter_mut().zip(over).take(3) {
                    *under = ((*over as u32 * alpha + *under as u32 * (255 - alpha) + 127) / 255) as u8;
                }
            }
        }
    }
}

struct Held<'a>(&'a CVPixelBuffer, CVPixelBufferLockFlags);

impl<'a> Held<'a> {
    fn new(buffer: &'a CVPixelBuffer, flags: CVPixelBufferLockFlags) -> Option<Self> {
        let held = unsafe { CVPixelBufferLockBaseAddress(buffer, flags) } == kCVReturnSuccess;
        held.then_some(Held(buffer, flags)).filter(|held| !held.base().is_null())
    }

    fn base(&self) -> *mut u8 {
        CVPixelBufferGetBaseAddress(self.0).cast()
    }

    fn stride(&self) -> usize {
        CVPixelBufferGetBytesPerRow(self.0)
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        unsafe { CVPixelBufferUnlockBaseAddress(self.0, self.1) };
    }
}

fn stamped(from: &CVPixelBuffer, onto: &CVPixelBuffer, size: (u32, u32), stamps: &[&Stamp]) -> Option<()> {
    let (width, height) = (size.0 as usize, size.1 as usize);
    let fits = |buffer| (CVPixelBufferGetWidth(buffer), CVPixelBufferGetHeight(buffer)) == (width, height);
    if !fits(from) || !fits(onto) {
        return None;
    }
    let (source, target) =
        (Held::new(from, CVPixelBufferLockFlags::ReadOnly)?, Held::new(onto, CVPixelBufferLockFlags(0))?);
    let (across, stride) = (source.stride(), target.stride());
    let (read, rows) = unsafe {
        (
            std::slice::from_raw_parts(source.base(), across * height),
            std::slice::from_raw_parts_mut(target.base(), stride * height),
        )
    };
    for (row, under) in read.chunks_exact(across).zip(rows.chunks_exact_mut(stride)) {
        under[..width * 4].copy_from_slice(&row[..width * 4]);
    }
    stamps.iter().for_each(|stamp| stamp.press(rows, stride));
    Some(())
}

fn placed(track: &AVAssetTrack, edit: &Edit) -> Option<CGAffineTransform> {
    let (turn, size) = unsafe { (track.preferredTransform(), track.naturalSize()) };
    let corners = [(0.0, 0.0), (size.width, 0.0), (0.0, size.height), (size.width, size.height)]
        .map(|(x, y)| (turn.a * x + turn.c * y + turn.tx, turn.b * x + turn.d * y + turn.ty));
    let least = |side: fn(&(f64, f64)) -> f64| corners.iter().map(side).fold(f64::INFINITY, f64::min);
    let most = |side: fn(&(f64, f64)) -> f64| corners.iter().map(side).fold(f64::NEG_INFINITY, f64::max);
    let (left, top) = (least(|corner| corner.0), least(|corner| corner.1));
    let (width, height) = (most(|corner| corner.0) - left, most(|corner| corner.1) - top);
    if width < 1.0 || height < 1.0 {
        return None;
    }
    let (across, down) = (edit.whole.0 as f64 / width, edit.whole.1 as f64 / height);
    Some(CGAffineTransform {
        a: turn.a * across,
        b: turn.b * down,
        c: turn.c * across,
        d: turn.d * down,
        tx: (turn.tx - left) * across - edit.corner.0 as f64,
        ty: (turn.ty - top) * down - edit.corner.1 as f64,
    })
}

fn frames(asset: &AVURLAsset, track: &AVAssetTrack, edit: &Edit) -> Option<Retained<AVAssetReaderOutput>> {
    let format = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
    unsafe {
        let format_key: &NSString = &*(kCVPixelBufferPixelFormatTypeKey as *const _ as *const NSString);
        let settings = NSDictionary::<NSString, AnyObject>::from_slices(&[format_key], &[format.as_ref()]);
        let output =
            AVAssetReaderVideoCompositionOutput::assetReaderVideoCompositionOutputWithVideoTracks_videoSettings(
                &NSArray::from_slice(&[track]),
                Some(&settings),
            );
        let layer = AVMutableVideoCompositionLayerInstruction::videoCompositionLayerInstructionWithAssetTrack(track);
        layer.setTransform_atTime(placed(track, edit)?, CMTime::with_seconds(0.0, SCALE));
        let whole = AVMutableVideoCompositionInstruction::videoCompositionInstruction();
        let length = CMTime::with_seconds(asset.duration().seconds().max(edit.cut.1) + 1.0, SCALE);
        whole.setTimeRange(CMTimeRange { start: CMTime::with_seconds(0.0, SCALE), duration: length });
        whole.setLayerInstructions(&NSArray::from_retained_slice(&[Retained::into_super(layer)]));
        let composition = AVMutableVideoComposition::videoComposition();
        composition.setFrameDuration(CMTime::new(1, MADE_RATE));
        composition.setRenderSize(CGSize { width: edit.size.0 as f64, height: edit.size.1 as f64 });
        composition.setColorPrimaries(AVVideoColorPrimaries_ITU_R_709_2);
        composition.setColorTransferFunction(AVVideoTransferFunction_ITU_R_709_2);
        composition.setColorYCbCrMatrix(AVVideoYCbCrMatrix_ITU_R_709_2);
        composition.setInstructions(&NSArray::from_retained_slice(&[ProtocolObject::from_retained(
            Retained::into_super(whole),
        )]));
        output.setVideoComposition(Some(&composition));
        Some(Retained::into_super(output))
    }
}

fn sound_settings(format: u32) -> Retained<NSDictionary<NSString, AnyObject>> {
    let names = ["AVFormatIDKey", "AVSampleRateKey", "AVNumberOfChannelsKey"].map(NSString::from_str);
    let numbers = [NSNumber::new_u32(format), NSNumber::new_f64(SOUND_RATE), NSNumber::new_u32(2)];
    let numbers = numbers.each_ref().map(|number| -> &AnyObject { number.as_ref() });
    NSDictionary::from_slices(&names.each_ref().map(|name| &**name), &numbers)
}

fn picture_settings(size: (u32, u32)) -> Option<Retained<NSDictionary<NSString, AnyObject>>> {
    unsafe {
        let colors = NSDictionary::<NSString, NSString>::from_slices(
            &[AVVideoColorPrimariesKey?, AVVideoTransferFunctionKey?, AVVideoYCbCrMatrixKey?],
            &[
                AVVideoColorPrimaries_ITU_R_709_2?,
                AVVideoTransferFunction_ITU_R_709_2?,
                AVVideoYCbCrMatrix_ITU_R_709_2?,
            ],
        );
        let (width, height) = (NSNumber::new_u32(size.0), NSNumber::new_u32(size.1));
        let rate = NSNumber::new_u32((size.0 * size.1 * 2).max(1000000));
        let quality = NSDictionary::<NSString, NSNumber>::from_slices(&[AVVideoAverageBitRateKey?], &[&rate]);
        Some(NSDictionary::from_slices(
            &[
                AVVideoCodecKey?,
                AVVideoWidthKey?,
                AVVideoHeightKey?,
                AVVideoColorPropertiesKey?,
                AVVideoCompressionPropertiesKey?,
            ],
            &[AVVideoCodecTypeH264?.as_ref(), width.as_ref(), height.as_ref(), colors.as_ref(), quality.as_ref()],
        ))
    }
}

struct Feed {
    output: Retained<AVAssetReaderOutput>,
    input: Retained<AVAssetWriterInput>,
}

fn feed(
    reader: &AVAssetReader,
    writer: &AVAssetWriter,
    kind: Option<&AVMediaType>,
    output: Retained<AVAssetReaderOutput>,
    settings: &NSDictionary<NSString, AnyObject>,
) -> Option<Feed> {
    unsafe {
        let kind = kind?;
        if !reader.canAddOutput(&output) || !writer.canApplyOutputSettings_forMediaType(Some(settings), kind) {
            return None;
        }
        let input = AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(kind, Some(settings));
        input.setExpectsMediaDataInRealTime(false);
        if !writer.canAddInput(&input) {
            return None;
        }
        reader.addOutput(&output);
        writer.addInput(&input);
        Some(Feed { output, input })
    }
}

struct Reel<'a> {
    feed: Feed,
    adaptor: Retained<AVAssetWriterInputPixelBufferAdaptor>,
    edit: &'a Edit,
    stamps: Vec<Stamp>,
    shown: Option<Retained<CMSampleBuffer>>,
    next: Option<Retained<CMSampleBuffer>>,
    frame: u32,
    frames: u32,
}

impl<'a> Reel<'a> {
    fn new(feed: Feed, edit: &'a Edit) -> Self {
        let (from, to) = edit.cut;
        let always = edit.cover.iter().map(|image| Stamp::new(f64::NEG_INFINITY, f64::INFINITY, image));
        let timed = edit.layers.iter().map(|Layer { from, to, image }| Stamp::new(*from, *to, image));
        let format = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
        let sides = [NSNumber::new_u32(edit.size.0), NSNumber::new_u32(edit.size.1)];
        let adaptor = unsafe {
            let key = |key| -> &NSString { &*(key as *const _ as *const NSString) };
            let settings = NSDictionary::<NSString, AnyObject>::from_slices(
                &[key(kCVPixelBufferPixelFormatTypeKey), key(kCVPixelBufferWidthKey), key(kCVPixelBufferHeightKey)],
                &[format.as_ref(), sides[0].as_ref(), sides[1].as_ref()],
            );
            AVAssetWriterInputPixelBufferAdaptor::assetWriterInputPixelBufferAdaptorWithAssetWriterInput_sourcePixelBufferAttributes(
                &feed.input,
                Some(&settings),
            )
        };
        let frames = ((to - from) * MADE_RATE as f64).round().max(1.0) as u32;
        let stamps = always.chain(timed).collect();
        Reel { feed, adaptor, edit, stamps, shown: None, next: None, frame: 0, frames }
    }

    fn step(&mut self) -> Option<()> {
        let time = self.edit.cut.0 + self.frame as f64 / MADE_RATE as f64;
        unsafe {
            loop {
                if self.next.is_none() {
                    self.next = self.feed.output.copyNextSampleBuffer();
                }
                let early = |next: &mut Retained<CMSampleBuffer>| {
                    next.presentation_time_stamp().seconds() <= time + 0.5 / MADE_RATE as f64
                };
                match self.next.take_if(early) {
                    Some(next) => self.shown = Some(next),
                    None => break,
                }
            }
            let picture = self.shown.as_ref().or(self.next.as_ref())?.image_buffer()?;
            let mut made = std::ptr::null_mut();
            let pool = self.adaptor.pixelBufferPool()?;
            if CVPixelBufferPool::create_pixel_buffer(None, &pool, std::ptr::NonNull::from(&mut made))
                != kCVReturnSuccess
            {
                return None;
            }
            let made = CFRetained::from_raw(std::ptr::NonNull::new(made)?);
            let stamps: Vec<&Stamp> =
                self.stamps.iter().filter(|stamp| (stamp.from..stamp.to).contains(&time)).collect();
            stamped(&picture, &made, self.edit.size, &stamps)?;
            if !self.adaptor.appendPixelBuffer_withPresentationTime(&made, CMTime::with_seconds(time, SCALE)) {
                return None;
            }
            self.frame += 1;
            if self.done() {
                self.feed.input.markAsFinished();
            }
        }
        Some(())
    }

    fn done(&self) -> bool {
        self.frame >= self.frames
    }
}

#[allow(deprecated)]
pub fn make(path: &Path, edit: &Edit, out: &Path, going: &dyn Fn(f64) -> bool) -> Result<(), String> {
    let (from, to) = edit.cut;
    unsafe {
        let asset = asset(path).ok_or(NOT_MADE)?;
        let reader = AVAssetReader::assetReaderWithAsset_error(&asset).map_err(|_| NOT_MADE)?;
        let start = CMTime::with_seconds(from, SCALE);
        reader.setTimeRange(CMTimeRange { start, duration: CMTime::with_seconds(to - from, SCALE) });
        let url = NSURL::fileURLWithPath(&NSString::from_str(out.to_str().ok_or(NOT_MADE)?));
        let kind = AVFileTypeMPEG4.ok_or(NOT_MADE)?;
        let writer = AVAssetWriter::assetWriterWithURL_fileType_error(&url, kind).map_err(|_| NOT_MADE)?;
        writer.setShouldOptimizeForNetworkUse(true);
        let tracks = asset.tracksWithMediaType(AVMediaTypeVideo.ok_or(NOT_MADE)?);
        let track = tracks.firstObject().filter(|track| track.isDecodable()).ok_or(NOT_MADE)?;
        let pictures = frames(&asset, &track, edit).ok_or(NOT_MADE)?;
        let settings = picture_settings(edit.size).ok_or(NOT_MADE)?;
        let pictures = feed(&reader, &writer, AVMediaTypeVideo, pictures, &settings).ok_or(NOT_MADE)?;
        let mut reel = Reel::new(pictures, edit);
        let tracks = asset.tracksWithMediaType(AVMediaTypeAudio.ok_or(NOT_MADE)?);
        let mut sound = None;
        if !tracks.is_empty() {
            let mix = AVAssetReaderAudioMixOutput::assetReaderAudioMixOutputWithAudioTracks_audioSettings(
                &tracks,
                Some(&sound_settings(PCM)),
            );
            let mix = Retained::into_super(mix);
            sound = Some(feed(&reader, &writer, AVMediaTypeAudio, mix, &sound_settings(AAC)).ok_or(NOT_MADE)?);
        }
        if !writer.startWriting() || !reader.startReading() {
            return Err(NOT_MADE.into());
        }
        writer.startSessionAtSourceTime(start);
        let stop = |reason: &str| {
            reader.cancelReading();
            writer.cancelWriting();
            Err(reason.to_string())
        };
        while !reel.done() || sound.is_some() {
            if !going(reel.frame as f64 / reel.frames as f64) {
                return stop(STOPPED);
            }
            let ready = !reel.done() && reel.feed.input.isReadyForMoreMediaData();
            if ready && objc2::rc::autoreleasepool(|_| reel.step()).is_none() {
                return stop(NOT_MADE);
            }
            let heard = sound.take_if(|sound| {
                sound.input.isReadyForMoreMediaData()
                    && !objc2::rc::autoreleasepool(|_| {
                        let sample = sound.output.copyNextSampleBuffer();
                        sample.is_some_and(|sample| sound.input.appendSampleBuffer(&sample))
                    })
            });
            if let Some(heard) = heard {
                heard.input.markAsFinished();
            }
            if reader.status() == AVAssetReaderStatus::Failed || writer.status() != AVAssetWriterStatus::Writing {
                return stop(NOT_MADE);
            }
            if !ready {
                std::thread::sleep(NAP);
            }
        }
        writer.endSessionAtSourceTime(CMTime::with_seconds(to, SCALE));
        if writer.finishWriting() { Ok(()) } else { Err(NOT_MADE.into()) }
    }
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
