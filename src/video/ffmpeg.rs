use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, SyncSender, TryRecvError, channel, sync_channel};
use std::time::{Duration, Instant};

use gpui::RenderImage;
use serde_json::Value;

use super::{Details, Edit, MADE_RATE, NOT_MADE, Picture, STOPPED, Sound};

const LONGEST: f64 = 1280.0;
const FASTEST: f64 = 30.0;
const RUN_UP: f64 = 10.0;
const PROBE_LIMIT: Duration = Duration::from_secs(8);
const PATIENCE: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Info {
    details: Details,
    rate: f64,
}

enum Note {
    Info(Info),
    Frame(f64, Arc<RenderImage>),
    Failed(String),
}

struct Voice {
    times: Receiver<(f64, Instant)>,
    asked: Instant,
}

pub struct Clip {
    path: PathBuf,
    notes: Receiver<Note>,
    info: Option<Info>,
    next: Option<(f64, Arc<RenderImage>)>,
    base: f64,
    since: Option<Instant>,
    playing: bool,
    waiting: bool,
    wanted: Option<f64>,
    shown: bool,
    muted: bool,
    voice: Option<Voice>,
}

fn command(program: &str) -> Option<Command> {
    let name = if cfg!(windows) { format!("{program}.exe") } else { program.to_owned() };
    let executable = crate::agents::find_in_path(&name).filter(|path| path.is_absolute());
    #[cfg(target_os = "macos")]
    let executable = executable.or_else(|| {
        ["/opt/homebrew/bin", "/usr/local/bin"].iter().map(|dir| Path::new(dir).join(&name)).find(|path| path.is_file())
    });
    let mut command = Command::new(executable?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    #[cfg(test)]
    command.env("SDL_AUDIODRIVER", "dummy");
    command.stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped());
    Some(command)
}

fn input(command: &mut Command, path: &Path) {
    let extension = path.extension().map(|ext| ext.to_string_lossy().to_lowercase()).unwrap_or_default();
    command.args(["-protocol_whitelist", "file"]);
    match extension.as_str() {
        "webm" => command.args(["-f", "matroska"]),
        _ => command.args(["-f", "mov", "-enable_drefs", "0"]),
    };
    command.arg("-i").arg(path);
}

fn probe(path: &Path) -> Option<Info> {
    let mut command = command("ffprobe")?;
    command.args(["-v", "error", "-of", "json", "-show_entries"]);
    command.arg("stream=codec_type,width,height,avg_frame_rate:stream_side_data=rotation:format=duration");
    input(&mut command, path);
    let mut child = command.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        stdout.take(1048576).read_to_string(&mut text).ok().map(|_| text)
    });
    let start = Instant::now();
    while child.try_wait().ok()?.is_none() {
        if start.elapsed() > PROBE_LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut info = parse(&reader.join().ok()??)?;
    if info.details.sound == Sound::Plays && self::command("ffplay").is_none() {
        info.details.sound = Sound::Unsupported;
    }
    Some(info)
}

fn parse(text: &str) -> Option<Info> {
    let json: Value = serde_json::from_str(text).ok()?;
    let streams = json["streams"].as_array()?;
    let of = |kind: &str| streams.iter().find(|stream| stream["codec_type"] == kind);
    let video = of("video")?;
    let side = |name: &str| video[name].as_u64().filter(|side| (1..=16384).contains(side)).map(|side| side as u32);
    let (width, height) = (side("width")?, side("height")?);
    let turned = video["side_data_list"]
        .as_array()
        .and_then(|list| list.iter().find_map(|data| data["rotation"].as_f64()))
        .is_some_and(|degrees| (degrees / 90.0).round() as i64 % 2 != 0);
    let (width, height) = if turned { (height, width) } else { (width, height) };
    let duration: f64 = json["format"]["duration"].as_str()?.parse().ok()?;
    if !duration.is_finite() || duration <= 0.0 {
        return None;
    }
    let rate = video["avg_frame_rate"].as_str().and_then(|rate| {
        let (over, under) = rate.split_once('/')?;
        Some(over.parse::<f64>().ok()? / under.parse::<f64>().ok()?)
    });
    let sound = if of("audio").is_some() { Sound::Plays } else { Sound::Silent };
    Some(Info {
        details: Details { width, height, duration, sound },
        rate: rate.filter(|rate| rate.is_finite()).unwrap_or(FASTEST).clamp(1.0, FASTEST),
    })
}

fn scaled(details: Details, longest: f64) -> (u32, u32) {
    let (width, height) = (details.width as f64, details.height as f64);
    let scale = (longest / width.max(height)).min(1.0);
    ((width * scale).round().max(1.0) as u32, (height * scale).round().max(1.0) as u32)
}

fn decode(path: &Path, from: f64, known: Option<Info>, notes: &SyncSender<Note>) -> Option<()> {
    let Some(mut command) = command("ffmpeg") else {
        return notes.send(Note::Failed("install FFmpeg to play this video".into())).ok();
    };
    let info = match known {
        Some(info) => info,
        None => {
            let info = probe(path)?;
            notes.send(Note::Info(info)).ok()?;
            info
        }
    };
    let (width, height) = scaled(info.details, LONGEST);
    command.args(["-v", "error", "-nostdin", "-ss", &format!("{from:.3}")]);
    input(&mut command, path);
    command.args(["-map", "0:v:0", "-an", "-sn", "-vf", &format!("fps={},scale={width}:{height}", info.rate)]);
    command.args(["-f", "rawvideo", "-pix_fmt", "bgra", "-"]);
    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    for index in 0u64.. {
        let mut bytes = vec![0; width as usize * height as usize * 4];
        if stdout.read_exact(&mut bytes).is_err() {
            break;
        }
        let Some(pixels) = image::RgbaImage::from_raw(width, height, bytes) else { break };
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]));
        if notes.send(Note::Frame(from + index as f64 / info.rate, image)).is_err() {
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Some(())
}

fn speak(path: &Path, from: f64, times: &Sender<(f64, Instant)>) -> Option<()> {
    let mut reader = command("ffmpeg")?;
    reader.args(["-v", "error", "-nostdin", "-ss", &format!("{from:.3}")]);
    input(&mut reader, path);
    reader.args(["-map", "0:a:0", "-ac", "2", "-af", "aresample=async=1:first_pts=0", "-f", "wav", "-"]);
    let mut player = command("ffplay")?;
    player.args(["-v", "error", "-stats", "-nodisp", "-autoexit", "-f", "wav", "-i", "-"]);
    let mut player = player.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().ok()?;
    let (mut stdin, stats) = (player.stdin.take()?, player.stderr.take()?);
    let mut reader = reader.spawn().ok()?;
    let mut sound = reader.stdout.take()?;
    std::thread::spawn(move || std::io::copy(&mut sound, &mut stdin));
    for line in BufReader::new(stats).split(b'\r').map_while(Result::ok) {
        let line = String::from_utf8_lossy(&line);
        let time: f64 = line.split_whitespace().next().and_then(|time| time.parse().ok()).unwrap_or(f64::NAN);
        if times.send((from + time.clamp(0.0, f64::MAX), Instant::now())).is_err() {
            break;
        }
    }
    for mut child in [player, reader] {
        let _ = child.kill();
        let _ = child.wait();
    }
    Some(())
}

pub fn stills(path: &Path, times: &[f64], longest: u32) -> Vec<Option<image::RgbaImage>> {
    let Some(info) = probe(path) else { return vec![None; times.len()] };
    let (width, height) = scaled(info.details, longest as f64);
    let still = |time: &f64| {
        let mut command = command("ffmpeg")?;
        command.args(["-v", "error", "-nostdin", "-ss", &format!("{time:.3}")]);
        input(&mut command, path);
        command.args(["-map", "0:v:0", "-an", "-sn", "-frames:v", "1", "-vf", &format!("scale={width}:{height}")]);
        command.args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"]);
        image::RgbaImage::from_raw(width, height, command.output().ok()?.stdout)
    };
    times.iter().map(still).collect()
}

pub fn make(path: &Path, edit: &Edit, out: &Path, going: &dyn Fn(f64) -> bool) -> Result<(), String> {
    let mut command = command("ffmpeg").ok_or("install FFmpeg to mark up this video")?;
    let failed = |_: std::io::Error| NOT_MADE.to_string();
    let (from, to) = edit.cut;
    let start = (from - RUN_UP).max(0.0);
    command.args(["-v", "error", "-nostdin", "-y", "-ss", &format!("{start:.3}")]);
    input(&mut command, path);
    let ((width, height), (left, top), (across, down)) = (edit.size, edit.corner, edit.whole);
    let mut filter = format!(
        "[0:v:0]fps={MADE_RATE}:start_time=0,scale={across}:{down},crop={width}:{height}:{left}:{top},setsar=1[v0]"
    );
    let folder = out.with_extension("layers");
    std::fs::create_dir_all(&folder).map_err(failed)?;
    let always = edit.cover.iter().map(|image| (image, String::new()));
    let timed = edit.layers.iter().map(|layer| {
        (&layer.image, format!(":enable='gte(t,{:.3})*lt(t,{:.3})'", layer.from - start, layer.to - start))
    });
    let mut last = 0;
    for (image, when) in always.chain(timed) {
        let file = folder.join(format!("{last}.png"));
        super::save_png(image, &file).map_err(|_| NOT_MADE)?;
        command.args(["-protocol_whitelist", "file", "-f", "png_pipe", "-i"]).arg(&file);
        let next = last + 1;
        filter += &format!(";[v{last}][{next}:v]overlay=format=auto{when}[v{next}]");
        last = next;
    }
    command.args(["-filter_complex", &filter, "-map", &format!("[v{last}]"), "-map", "0:a:0?", "-sn", "-dn"]);
    command.args(["-ss", &format!("{:.3}", from - start), "-t", &format!("{:.3}", to - from)]);
    command.args(["-map_metadata", "-1", "-map_chapters", "-1", "-pix_fmt", "yuv420p", "-movflags", "+faststart"]);
    command.args(["-progress", "pipe:1", "-f", "mp4"]).arg(out);
    let made = run(command, to - from, going);
    let _ = std::fs::remove_dir_all(&folder);
    made
}

fn run(mut command: Command, length: f64, going: &dyn Fn(f64) -> bool) -> Result<(), String> {
    let mut child = command.spawn().map_err(|_| NOT_MADE)?;
    let stdout = child.stdout.take().ok_or(NOT_MADE)?;
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        let Some(time) = line.strip_prefix("out_time_us=") else { continue };
        if !going(time.parse::<f64>().unwrap_or(0.0) / 1000000.0 / length) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(STOPPED.into());
        }
    }
    let ended = child.wait().is_ok_and(|status| status.success());
    if ended { Ok(()) } else { Err(NOT_MADE.into()) }
}

fn start(path: &Path, from: f64, known: Option<Info>) -> Receiver<Note> {
    let (sender, notes) = sync_channel(3);
    let path = path.to_path_buf();
    std::thread::spawn(move || decode(&path, from, known, &sender));
    notes
}

impl Clip {
    pub fn open(path: &Path) -> Self {
        Clip {
            path: path.to_path_buf(),
            notes: start(path, 0.0, None),
            info: None,
            next: None,
            base: 0.0,
            since: None,
            playing: false,
            waiting: true,
            wanted: None,
            shown: false,
            muted: false,
            voice: None,
        }
    }

    fn restart(&mut self, time: f64) {
        self.notes = start(&self.path, time, self.info);
        self.next = None;
        self.base = time;
        self.since = None;
        self.waiting = true;
        self.voice = None;
    }

    fn run(&mut self) {
        let heard = !self.muted && self.info.is_some_and(|info| info.details.sound == Sound::Plays);
        self.since = (!heard).then(Instant::now);
        self.voice = heard.then(|| {
            let (sender, times) = channel();
            let (path, from) = (self.path.clone(), self.base);
            std::thread::spawn(move || speak(&path, from, &sender));
            Voice { times, asked: Instant::now() }
        });
    }

    fn follow_voice(&mut self) {
        let Some(voice) = &self.voice else { return };
        let gone = loop {
            match voice.times.try_recv() {
                Ok((time, _)) if time.is_nan() => {}
                Ok((time, at)) => (self.base, self.since) = (time, Some(at)),
                Err(TryRecvError::Empty) => break self.since.is_none() && voice.asked.elapsed() > PATIENCE,
                Err(TryRecvError::Disconnected) => break true,
            }
        };
        if gone {
            self.voice = None;
            self.since.get_or_insert_with(Instant::now);
        }
    }
}

impl super::Clip for Clip {
    fn details(&self) -> Option<Details> {
        self.info.map(|info| info.details)
    }

    fn next(&mut self) -> Result<Option<Picture>, String> {
        self.follow_voice();
        let mut picture = None;
        let ended = loop {
            if let Some((at, image)) = self.next.take() {
                if !self.waiting && at > self.time() {
                    self.next = Some((at, image));
                    break false;
                }
                if self.waiting {
                    self.waiting = false;
                    self.base = at;
                    if self.playing && self.wanted.is_none() {
                        self.run();
                    }
                }
                self.shown = true;
                picture = Some(Picture::Pixels(image));
            }
            match self.notes.try_recv() {
                Ok(Note::Info(info)) => self.info = Some(info),
                Ok(Note::Frame(at, image)) => self.next = Some((at, image)),
                Ok(Note::Failed(reason)) => return Err(reason),
                Err(TryRecvError::Empty) => break false,
                Err(TryRecvError::Disconnected) => break true,
            }
        };
        if ended && !self.shown {
            return Err("could not play video".into());
        }
        if ended && picture.is_none() && (self.playing || self.waiting) {
            self.base = self.info.map_or(0.0, |info| info.details.duration);
            self.since = None;
            self.playing = false;
            self.waiting = false;
            self.voice = None;
        }
        if !self.waiting
            && let Some(time) = self.wanted.take()
        {
            self.restart(time);
        }
        Ok(picture)
    }

    fn waiting(&self) -> bool {
        self.waiting
    }

    fn time(&self) -> f64 {
        let time = self.wanted.unwrap_or(self.base + self.since.map_or(0.0, |since| since.elapsed().as_secs_f64()));
        time.min(self.info.map_or(0.0, |info| info.details.duration))
    }

    fn playing(&self) -> bool {
        self.playing
    }

    fn play(&mut self) {
        self.playing = true;
        if !self.waiting {
            self.run();
        }
    }

    fn pause(&mut self) {
        self.base = self.time();
        self.since = None;
        self.playing = false;
        self.voice = None;
    }

    fn seek(&mut self, time: f64) {
        if self.waiting {
            self.wanted = Some(time);
        } else {
            self.restart(time);
        }
    }

    fn mute(&mut self, muted: bool) {
        self.muted = muted;
        if self.playing && !self.waiting {
            self.base = self.time();
            self.run();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Clip as _;
    use super::*;

    #[test]
    fn reads_what_ffprobe_prints() {
        let text = r#"{"streams":[{"codec_type":"audio"},{"codec_type":"video","width":1920,"height":1080,
            "avg_frame_rate":"30000/1001","side_data_list":[{"rotation":-90}]}],"format":{"duration":"12.500000"}}"#;
        let info = parse(text).unwrap();
        let details = Details { width: 1080, height: 1920, duration: 12.5, sound: Sound::Plays };
        assert_eq!(info.details, details);
        assert!((info.rate - 29.97).abs() < 0.01);
        assert_eq!(scaled(details, LONGEST), (720, 1280));
        for wrong in
            ["", "{}", r#"{"streams":[{"codec_type":"video","width":0,"height":9}],"format":{"duration":"1"}}"#]
        {
            assert!(parse(wrong).is_none(), "{wrong}");
        }
        for duration in ["NaN", "inf", "-1", "0", "words"] {
            assert!(parse(&text.replace("12.500000", duration)).is_none(), "{duration}");
        }
    }

    #[test]
    fn plays_and_seeks_a_real_file() {
        let Some(path) = std::env::var_os("NUCLI_TEST_VIDEO") else { return };
        let mut clip = Clip::open(Path::new(&path));
        let settle = |clip: &mut Clip| {
            let start = Instant::now();
            while clip.waiting() && start.elapsed() < Duration::from_secs(10) {
                clip.next().unwrap();
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(!clip.waiting());
        };
        settle(&mut clip);
        assert_eq!((clip.time(), clip.playing()), (0.0, false));
        clip.mute(true);
        clip.play();
        std::thread::sleep(Duration::from_millis(300));
        assert!(clip.next().unwrap().is_some() && clip.time() >= 0.3);
        clip.pause();
        clip.seek(1.0);
        clip.seek(1.5);
        settle(&mut clip);
        assert_eq!((clip.time(), clip.playing()), (1.5, false));
        let end = clip.details().unwrap().duration;
        clip.seek(end - 0.1);
        settle(&mut clip);
        clip.play();
        std::thread::sleep(Duration::from_millis(300));
        clip.next().unwrap();
        clip.next().unwrap();
        assert_eq!((clip.time(), clip.playing()), (end, false));
    }

    #[test]
    fn follows_the_sound_and_goes_on_without_it() {
        let folder = std::env::temp_dir().join("nucli-tests").join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("harbor.mp4");
        let filmed = super::command("ffmpeg").is_some_and(|mut command| {
            command.args(["-v", "error", "-f", "lavfi", "-i", "color=s=64x64:r=30:d=4"]);
            command.args(["-f", "lavfi", "-i", "sine=d=2"]).arg(&path).status().is_ok_and(|status| status.success())
        });
        if !filmed || super::command("ffplay").is_none() || super::command("ffprobe").is_none() {
            return;
        }
        let mut clip = Clip::open(&path);
        let until = |clip: &mut Clip, done: &dyn Fn(&Clip) -> bool| {
            let start = Instant::now();
            while !done(clip) {
                assert!(start.elapsed() < Duration::from_secs(10), "{} {}", clip.time(), clip.playing());
                clip.next().unwrap();
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        until(&mut clip, &|clip| !clip.waiting());
        assert_eq!(clip.details().unwrap().sound, Sound::Plays);
        clip.play();
        assert!(clip.voice.is_some() && clip.since.is_none());
        until(&mut clip, &|clip| clip.time() > 0.5);
        assert!(clip.voice.is_some());
        clip.mute(true);
        let time = clip.time();
        assert!(clip.voice.is_none() && clip.since.is_some());
        until(&mut clip, &|clip| clip.time() > time + 0.2);
        clip.mute(false);
        assert!(clip.voice.is_some() && clip.time() > time + 0.2);
        clip.pause();
        assert!(clip.voice.is_none());
        clip.seek(1.5);
        clip.play();
        until(&mut clip, &|clip| !clip.waiting());
        assert!(clip.voice.is_some() && clip.time() >= 1.5);
        until(&mut clip, &|clip| clip.voice.is_none());
        assert!(clip.playing() && clip.time() < 3.0, "{}", clip.time());
        until(&mut clip, &|clip| !clip.playing());
        assert_eq!(clip.time(), clip.details().unwrap().duration);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
