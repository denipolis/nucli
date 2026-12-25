use gpui::{
    App, Context, InteractiveElement, IntoElement, ObjectFit, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Window, div, img, px,
};
use std::{
    cell::Cell,
    hash::{DefaultHasher, Hash, Hasher},
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(IntoElement)]
pub struct Media {
    pub index: usize,
    pub video: bool,
    pub path: String,
    pub caption: String,
    pub id: String,
    pub session: gpui::WeakEntity<crate::session::Session>,
}

fn resolve(path: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    if roots.is_empty() || path.contains("://") || path.starts_with("\\") || path.starts_with("//") {
        return None;
    }
    let path = crate::paths::expand(path);
    let absolute = path.is_absolute();
    let roots: Vec<_> = roots.iter().filter_map(|root| root.canonicalize().ok()).collect();
    let paths = if absolute { vec![path] } else { roots.iter().map(|root| root.join(&path)).collect() };
    let temporary = [
        std::env::temp_dir(),
        #[cfg(unix)]
        PathBuf::from("/tmp"),
    ];
    let temporary: Vec<_> = temporary.into_iter().filter_map(|root| root.canonicalize().ok()).collect();
    paths.into_iter().find_map(|path| {
        let path = path.canonicalize().ok()?;
        if !(roots.iter().any(|root| path.starts_with(root))
            || absolute && temporary.iter().any(|root| path.starts_with(root)))
        {
            return None;
        }
        let meta = path.metadata().ok()?;
        (meta.is_file() && meta.len() <= 512 * 1024 * 1024).then_some(path)
    })
}

fn output(program: &str, args: &[&str], limit: usize, alive: &AtomicBool) -> Option<Vec<u8>> {
    if !alive.load(Ordering::Relaxed) {
        return None;
    }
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
    let mut child =
        command.args(args).stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped()).spawn().ok()?;
    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() <= limit).then_some(bytes)
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return reader.join().ok()?.filter(|_| status.success()),
            Ok(None) if alive.load(Ordering::Relaxed) && start.elapsed() < Duration::from_secs(8) => {
                std::thread::sleep(Duration::from_millis(10))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
        }
    }
}

fn input_format(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "mp4" | "mov" | "m4v" => Some("mov"),
        "webm" => Some("matroska"),
        _ => None,
    }
}

fn duration(path: &Path, alive: &AtomicBool) -> Option<f64> {
    let format = input_format(path)?;
    let mut args = vec!["-v", "error", "-max_alloc", "100663296", "-protocol_whitelist", "file", "-f", format];
    if format == "mov" {
        args.extend(["-enable_drefs", "0"]);
    }
    args.extend(["-i", path.to_str()?, "-show_entries", "format=duration", "-of", "default=nw=1:nk=1"]);
    let bytes = output("ffprobe", &args, 128, alive)?;
    parse_duration(&bytes)
}

fn parse_duration(bytes: &[u8]) -> Option<f64> {
    let value: f64 = std::str::from_utf8(bytes).ok()?.trim().parse().ok()?;
    (value.is_finite() && value > 0. && value <= 86400.).then_some(value)
}

fn frame(path: &Path, time: f64, alive: &AtomicBool) -> Option<Arc<gpui::Image>> {
    let format = input_format(path)?;
    let mut args = vec![
        "-v",
        "error",
        "-nostdin",
        "-max_alloc",
        "100663296",
        "-max_pixels",
        "16777216",
        "-protocol_whitelist",
        "file",
        "-f",
        format,
    ];
    if format == "mov" {
        args.extend(["-enable_drefs", "0"]);
    }
    let time = format!("{time:.3}");
    args.extend([
        "-ss",
        &time,
        "-i",
        path.to_str()?,
        "-map",
        "0:v:0",
        "-an",
        "-sn",
        "-frames:v",
        "1",
        "-vf",
        "scale=640:360:force_original_aspect_ratio=decrease",
        "-f",
        "image2pipe",
        "-vcodec",
        "png",
        "-threads",
        "1",
        "-",
    ]);
    let bytes = output("ffmpeg", &args, 2 * 1024 * 1024, alive)?;
    (!bytes.is_empty()).then(|| Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes)))
}

struct Player {
    path: Option<PathBuf>,
    image: Option<Arc<gpui::Image>>,
    duration: f64,
    time: f64,
    playing: bool,
    loading: bool,
    error: bool,
    video: bool,
    task: Option<gpui::Task<()>>,
    alive: Arc<AtomicBool>,
    last_visible: Rc<Cell<Instant>>,
    watchdog: Option<gpui::Task<()>>,
    remote_file: Option<Arc<Downloaded>>,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

impl Player {
    fn stop(&mut self) {
        self.playing = false;
        self.task = None;
        self.loading = false;
        self.alive.store(false, Ordering::Relaxed);
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        self.playing = !self.playing;
        if !self.playing {
            self.stop();
            self.watchdog = None;
        } else if !self.loading {
            self.load(if self.time + 0.125 >= self.duration { 0. } else { self.time }, cx);
        }
        if self.playing {
            self.last_visible.set(Instant::now());
            self.watchdog = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(250)).await;
                    let keep = this
                        .update(cx, |this, cx| {
                            if this.last_visible.get().elapsed() > Duration::from_secs(1) {
                                this.stop();
                                this.image = None;
                                cx.notify();
                            }
                            if this.playing {
                                cx.notify();
                            }
                            this.playing
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            }));
        }
        cx.notify();
    }

    fn seek_by(&mut self, delta: f64, cx: &mut Context<Self>) {
        let time = (self.time + delta).clamp(0., (self.duration - 0.125).max(0.));
        self.alive.store(false, Ordering::Relaxed);
        self.task = None;
        self.time = time;
        self.load(time, cx);
    }

    fn load(&mut self, time: f64, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else { return };
        self.loading = true;
        if !self.alive.load(Ordering::Relaxed) {
            self.alive = Arc::new(AtomicBool::new(true));
        }
        let alive = self.alive.clone();
        let remote_file = self.remote_file.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let start = Instant::now();
            let image = cx
                .background_executor()
                .spawn(async move {
                    let _file = remote_file;
                    frame(&path, time, &alive)
                })
                .await;
            let delay = Duration::from_millis(125).saturating_sub(start.elapsed());
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                this.error = image.is_none();
                if let Some(image) = image {
                    this.image = Some(image);
                    this.time = time;
                }
                if this.playing && !this.error && time + 0.125 < this.duration {
                    this.load(time + 0.125, cx);
                } else {
                    this.playing = false;
                }
                cx.notify();
            });
        }));
    }
}

struct Downloaded(PathBuf);

impl Drop for Downloaded {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        if let Some(parent) = self.0.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }
}

pub(crate) fn relative_media(project: &str, path: &str) -> Option<String> {
    if project.is_empty() || path.contains("://") || path.starts_with("//") || path.starts_with('\\') {
        return None;
    }
    let path = path.replace('\\', "/");
    let project = project.replace('\\', "/");
    let relative = if path.starts_with('/') || path.as_bytes().get(1) == Some(&b':') {
        path.strip_prefix(project.trim_end_matches('/'))?.strip_prefix('/')?
    } else {
        path.trim_start_matches("./")
    };
    if relative.split('/').any(|part| matches!(part, "" | "." | "..") || part.contains([':', '\0'])) {
        return None;
    }
    Some(relative.into())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Origin {
    key: crate::uplink::wire::Key,
    conn: u64,
    tab: String,
    project: String,
    workspace: String,
}

impl Origin {
    fn current(session: &crate::session::Session, cx: &App) -> Option<Self> {
        let remote = session.remote.as_ref().filter(|remote| remote.online && !remote.root.is_empty())?;
        let uplink = crate::uplink::uplink(cx)?;
        let link = uplink.read(cx).links.get(&remote.key)?;
        let tab = link.catalog.as_ref()?.tab(&remote.tab)?;
        if tab.project != remote.root {
            return None;
        }
        Some(Self {
            key: remote.key,
            conn: link.conn,
            tab: remote.tab.clone(),
            project: remote.root.clone(),
            workspace: tab.workspace.clone(),
        })
    }

    pub(crate) fn from_link(key: crate::uplink::wire::Key, link: &crate::uplink::Link, tab: &str) -> Option<Self> {
        let tab = link.catalog.as_ref()?.tab(tab)?;
        if tab.project.is_empty() {
            return None;
        }
        Some(Self {
            key,
            conn: link.conn,
            tab: tab.id.clone(),
            project: tab.project.clone(),
            workspace: tab.workspace.clone(),
        })
    }

    fn same_scope(&self, other: &Self) -> bool {
        self.key == other.key
            && self.tab == other.tab
            && self.project == other.project
            && self.workspace == other.workspace
    }

    fn active(&self, session: &gpui::WeakEntity<crate::session::Session>, message: &MessageOrigin, cx: &App) -> bool {
        session
            .read_with(cx, |session, cx| {
                Self::current(session, cx).as_ref() == Some(self)
                    && session.chat.shown
                    && message.matches(session)
                    && crate::store::store(cx)
                        .read(cx)
                        .shower_of(&session.id)
                        .is_some_and(|workspace| workspace.shows(&session.id))
            })
            .unwrap_or(false)
    }
}

#[derive(Clone, Debug)]
struct MessageOrigin {
    agent: Option<String>,
    index: usize,
    generation: uuid::Uuid,
}

impl MessageOrigin {
    fn current(session: &crate::session::Session, index: usize) -> Option<Self> {
        let (agent, messages) = match &session.chat.agent {
            Some(agent) => (Some(agent.id.clone()), agent.messages()),
            None => (None, session.chat.messages.clone()),
        };
        let recorded = session.chat.remote_media_origins.get(&agent)?.get(index)?;
        let message = messages.get(index)?;
        if !recorded.matches(message) {
            return None;
        }
        Some(Self { agent, index, generation: recorded.generation })
    }

    fn matches(&self, session: &crate::session::Session) -> bool {
        Self::current(session, self.index)
            .is_some_and(|current| current.agent == self.agent && current.generation == self.generation)
    }
}

pub(crate) struct RecordedOrigin {
    origin: Option<Origin>,
    generation: uuid::Uuid,
    role: crate::messages::Role,
    length: usize,
    hash: u64,
}

fn text_hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

impl RecordedOrigin {
    fn matches(&self, message: &crate::messages::Message) -> bool {
        self.role == message.role
            && message.text.get(..self.length).is_some_and(|prefix| text_hash(prefix) == self.hash)
    }
}

pub(crate) fn record_origins(
    origins: &mut Vec<RecordedOrigin>,
    messages: &[crate::messages::Message],
    origin: Option<Origin>,
) {
    origins.truncate(messages.len());
    for (index, message) in messages.iter().enumerate() {
        if let Some(recorded) = origins.get_mut(index).filter(|recorded| recorded.matches(message)) {
            recorded.length = message.text.len();
            recorded.hash = text_hash(&message.text);
            continue;
        }
        let recorded = RecordedOrigin {
            origin: origin.clone(),
            generation: uuid::Uuid::new_v4(),
            role: message.role,
            length: message.text.len(),
            hash: text_hash(&message.text),
        };
        if index < origins.len() {
            origins[index] = recorded;
        } else {
            origins.push(recorded);
        }
    }
}

fn label(caption: &str, path: &str) -> SharedString {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    SharedString::from(if caption.is_empty() { name } else { caption }.to_string())
}

fn link(
    label: SharedString,
    path: PathBuf,
    session: gpui::WeakEntity<crate::session::Session>,
    theme: &crate::theme::Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id("picture-link")
        .cursor_pointer()
        .text_color(theme.accent)
        .underline()
        .text_decoration_color(theme.accent.opacity(0.6))
        .child(label)
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            let _ = session.update(cx, |_, cx| cx.emit(crate::session::SessionEvent::OpenPath(path.clone(), None)));
        })
}

impl Media {
    fn render_remote(self, window: &mut Window, cx: &mut App) -> gpui::Stateful<gpui::Div> {
        let theme = crate::ui::theme(cx);
        let origin = self
            .session
            .read_with(cx, |session, cx| {
                let message = MessageOrigin::current(session, self.index)?;
                let recorded =
                    session.chat.remote_media_origins.get(&message.agent)?.get(self.index)?.origin.as_ref()?;
                let current = Origin::current(session, cx)?;
                recorded.same_scope(&current).then_some((current, message))
            })
            .ok()
            .flatten();
        let session_id = self.session.read_with(cx, |session, _| session.id.clone()).unwrap_or_default();
        let key = SharedString::from(format!(
            "remote-media-{session_id}-{}-{}-{}-{:?}",
            self.id,
            self.video,
            self.path,
            origin.as_ref().map(|(origin, message)| (origin, &message.agent, message.generation))
        ));
        let video = self.video;
        let entity = window.use_keyed_state(key.clone(), cx, |_, _| Player {
            path: None,
            image: None,
            duration: 0.,
            time: 0.,
            playing: false,
            loading: false,
            error: false,
            video,
            task: None,
            alive: Arc::new(AtomicBool::new(true)),
            last_visible: Rc::new(Cell::new(Instant::now())),
            watchdog: None,
            remote_file: None,
        });
        let relative = origin.as_ref().and_then(|(origin, _)| relative_media(&origin.project, &self.path));
        let text = label(&self.caption, &self.path);
        let mut card = div().id(key).flex().flex_col().gap(px(4.)).child(self.path).child(self.caption);
        let (Some((origin, message)), Some(relative)) = (origin, relative) else {
            return card.child(div().text_color(theme.faint).child("Media unavailable in the paired project."));
        };
        let extension =
            Path::new(&relative).extension().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
        if !video {
            let path = Path::new(&origin.project).join(relative);
            return div().id("picture").flex().child(link(text, path, self.session, &theme));
        }
        if !matches!(extension.as_str(), "mp4" | "mov" | "m4v" | "webm") {
            return card.child(div().text_color(theme.faint).child("Unsupported video format."));
        }
        let player = entity.read(cx);
        if player.path.is_some() || player.loading {
            return card.child(entity.update(cx, |player, cx| player.render(window, cx)));
        }
        if player.error {
            card = card.child(div().text_color(theme.faint).child("Media unavailable or transfer interrupted."));
        }
        let session = self.session;
        card.child(
            div()
                .id("load-remote-media")
                .cursor_pointer()
                .border_1()
                .border_color(theme.border)
                .px(px(6.))
                .child("Load video")
                .on_click(move |_, _, cx| {
                    if !origin.active(&session, &message, cx) {
                        return;
                    }
                    let Some(uplink) = crate::uplink::uplink(cx) else { return };
                    if entity.read(cx).loading || entity.read(cx).path.is_some() {
                        return;
                    }
                    let target = std::env::temp_dir()
                        .join(format!("nucli-media-{}", uuid::Uuid::new_v4()))
                        .join(format!("video.{extension}"));
                    let (request, mut received) = uplink.update(cx, |uplink, cx| {
                        uplink.download_bounded(origin.key, &origin.project, &relative, (target, 512 * 1024 * 1024), cx)
                    });
                    let origin = origin.clone();
                    let session = session.clone();
                    let message = message.clone();
                    entity.update(cx, |player, cx| {
                        player.loading = true;
                        player.error = false;
                        player.alive = Arc::new(AtomicBool::new(true));
                        let alive = player.alive.clone();
                        cx.notify();
                        cx.spawn(async move |this, cx| {
                            let start = Instant::now();
                            let outcome = loop {
                                let active =
                                    this.update(cx, |_, cx| origin.active(&session, &message, cx)).unwrap_or(false);
                                if !active || start.elapsed() > Duration::from_secs(120) {
                                    if let Some(id) = request {
                                        uplink.update(cx, |uplink, _| uplink.cancel_download(origin.key, id));
                                    }
                                    drop(received.await.ok().and_then(Result::ok).map(Downloaded));
                                    break None;
                                }
                                match received.try_recv() {
                                    Ok(Some(result)) => break result.ok().map(Downloaded),
                                    Err(_) => break None,
                                    Ok(None) => cx.background_executor().timer(Duration::from_millis(100)).await,
                                }
                            };
                            let active =
                                this.update(cx, |_, cx| origin.active(&session, &message, cx)).unwrap_or(false);
                            if let Some(file) = outcome.filter(|_| active) {
                                let file = Arc::new(file);
                                let worker = file.clone();
                                let (image, length) = cx
                                    .background_executor()
                                    .spawn(async move {
                                        let length = duration(&worker.0, &alive).unwrap_or_default();
                                        (if length > 0. { frame(&worker.0, 0., &alive) } else { None }, length)
                                    })
                                    .await;
                                let _ = this.update(cx, |player, cx| {
                                    player.loading = false;
                                    player.error = image.is_none() || !origin.active(&session, &message, cx);
                                    if !player.error {
                                        player.path = Some(file.0.clone());
                                        player.remote_file = Some(file);
                                        player.image = image;
                                        player.duration = length;
                                    }
                                    cx.notify();
                                });
                                loop {
                                    cx.background_executor().timer(Duration::from_millis(250)).await;
                                    let keep = this
                                        .update(cx, |player, cx| {
                                            if origin.active(&session, &message, cx) && player.remote_file.is_some() {
                                                return true;
                                            }
                                            player.stop();
                                            player.image = None;
                                            player.path = None;
                                            player.remote_file = None;
                                            player.duration = 0.;
                                            cx.notify();
                                            false
                                        })
                                        .unwrap_or(false);
                                    if !keep {
                                        break;
                                    }
                                }
                            } else {
                                let _ = this.update(cx, |player, cx| {
                                    player.loading = false;
                                    player.error = true;
                                    cx.notify();
                                });
                            }
                        })
                        .detach();
                    });
                }),
        )
    }
}

impl RenderOnce for Media {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.session.read_with(cx, |session, _| session.remote.is_some()).unwrap_or(false) {
            return self.render_remote(window, cx);
        }
        let roots = self
            .session
            .read_with(cx, |session, _| {
                if session.remote.is_some() {
                    return Vec::new();
                }
                let mut roots = vec![session.working_dir().to_path_buf(), session.project.clone()];
                roots.extend(session.chat.roots.clone());
                roots
            })
            .unwrap_or_default();
        let session_id = self.session.read_with(cx, |session, _| session.id.clone()).unwrap_or_default();
        let key = SharedString::from(format!("{session_id}-{}-{}-{}-{roots:?}", self.id, self.video, self.path));
        let path = self.path.clone();
        if !self.video {
            let found = window.use_keyed_state(key.clone(), cx, move |_, cx| {
                cx.spawn(async move |this, cx| {
                    let found = cx.background_executor().spawn(async move { resolve(&path, &roots) }).await;
                    let _ = this.update(cx, |this: &mut Option<Option<PathBuf>>, cx| {
                        *this = Some(found);
                        cx.notify();
                    });
                })
                .detach();
                None
            });
            let theme = crate::ui::theme(cx);
            let text = label(&self.caption, &self.path);
            let line = div().id(key).flex();
            return match found.read(cx).clone() {
                Some(Some(file)) => line.child(
                    link(text, file.clone(), self.session, &theme)
                        .tooltip(move |_, cx| crate::chat_preview::file(file.clone(), None, None, cx)),
                ),
                Some(None) => line.text_color(theme.faint).child(format!("{text}: file unavailable ({})", self.path)),
                None => line.text_color(theme.muted).child(text),
            };
        }
        let video = self.video;
        let entity = window.use_keyed_state(key.clone(), cx, move |_, cx| {
            let alive = Arc::new(AtomicBool::new(true));
            let worker_alive = alive.clone();
            let task = cx.spawn(async move |this, cx| {
                let (path, image, duration) = cx
                    .background_executor()
                    .spawn(async move {
                        let path = resolve(&path, &roots);
                        let duration = path.as_deref().and_then(|path| duration(path, &worker_alive)).unwrap_or(0.);
                        let image =
                            path.as_deref().filter(|_| duration > 0.).and_then(|path| frame(path, 0., &worker_alive));
                        (path, image, duration)
                    })
                    .await;
                let _ = this.update(cx, |this: &mut Player, cx| {
                    this.path = path;
                    this.error = image.is_none();
                    this.image = image;
                    this.duration = duration;
                    this.loading = false;
                    cx.notify();
                });
            });
            Player {
                path: None,
                image: None,
                duration: 0.,
                time: 0.,
                playing: false,
                loading: true,
                error: false,
                video,
                task: Some(task),
                alive,
                last_visible: Rc::new(Cell::new(Instant::now())),
                watchdog: None,
                remote_file: None,
            }
        });
        let source = entity.read(cx).path.clone();
        let session = self.session;
        let label = div().child(self.path);
        let theme = crate::ui::theme(cx);
        let source = source.map(|path| {
            div()
                .id("media-source")
                .text_color(theme.text)
                .cursor_pointer()
                .border_1()
                .border_color(theme.border)
                .px(px(6.))
                .child("Open source")
                .on_click(move |_, _, cx| {
                    let _ =
                        session.update(cx, |_, cx| cx.emit(crate::session::SessionEvent::OpenPath(path.clone(), None)));
                })
        });
        let body = entity.update(cx, |player, cx| player.render(window, cx));
        div().id(key).flex().flex_col().gap(px(4.)).child(label).child(body).children(source).child(self.caption)
    }
}

impl Player {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        if self.video && self.image.is_none() && !self.loading && !self.error && self.duration > 0. {
            self.load(self.time, cx);
        }
        let theme = crate::ui::theme(cx);
        let mut body = div().relative().flex().flex_col().w_full();
        if let Some(image) = &self.image {
            body = body.child(img(image.clone()).w_full().h(px(240.)).object_fit(ObjectFit::Contain));
        } else {
            body =
                body.child(div().h(px(240.)).flex().items_center().justify_center().text_color(theme.faint).child(
                    if self.error { "Media unavailable (file, format or decoder)" } else { "Loading media…" },
                ));
        }
        if self.error && self.image.is_some() {
            body = body.child(div().text_color(theme.faint).child("Video frame unavailable"));
        }
        if self.video && self.duration > 0. {
            body = body.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("play")
                            .bg(theme.elevated)
                            .border_1()
                            .border_color(theme.border)
                            .text_color(theme.text)
                            .px(px(6.))
                            .cursor_pointer()
                            .child(if self.playing { "Pause" } else { "Play" })
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
                    )
                    .child(
                        div()
                            .id("back")
                            .bg(theme.elevated)
                            .border_1()
                            .border_color(theme.border)
                            .text_color(theme.text)
                            .px(px(6.))
                            .cursor_pointer()
                            .child("-5s")
                            .on_click(cx.listener(|this, _, _, cx| this.seek_by(-5., cx))),
                    )
                    .child(
                        div()
                            .id("forward")
                            .bg(theme.elevated)
                            .border_1()
                            .border_color(theme.border)
                            .text_color(theme.text)
                            .px(px(6.))
                            .cursor_pointer()
                            .child("+5s")
                            .on_click(cx.listener(|this, _, _, cx| this.seek_by(5., cx))),
                    )
                    .child(format!("{:.1} / {:.1}s · Muted", self.time, self.duration)),
            );
        }
        let visible = self.last_visible.clone();
        body.child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    if bounds.intersects(&window.content_mask().bounds) {
                        visible.set(Instant::now());
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nucli_core::viz_media::picture;

    #[test]
    fn paired_media_paths_and_streamed_origins() {
        use crate::messages::{Message, Role};
        let origin = Origin {
            key: [1; 32],
            conn: 1,
            tab: "tab".into(),
            project: "/work/project".into(),
            workspace: "workspace-a".into(),
        };
        let moved = Origin { project: "/work/other".into(), ..origin.clone() };
        let renewed = Origin { conn: 2, ..origin.clone() };
        assert!(origin.same_scope(&renewed));
        assert_ne!(origin, renewed);
        assert!(!origin.same_scope(&moved));
        assert!(!origin.same_scope(&Origin { key: [2; 32], ..origin.clone() }));
        assert!(!origin.same_scope(&Origin { tab: "other".into(), ..origin.clone() }));
        assert!(!origin.same_scope(&Origin { workspace: "other".into(), ..origin.clone() }));
        for path in ["reports/chart.png", "./reports/chart.png", "/work/project/reports/chart.png"] {
            assert_eq!(relative_media(&origin.project, path).as_deref(), Some("reports/chart.png"));
        }
        for path in [
            "../chart.png",
            "reports/../chart.png",
            "/work/project-other/chart.png",
            "https://example.com/chart.png",
            "//host/share/chart.png",
            "C:chart.png",
            "/tmp/chart.png",
        ] {
            assert!(relative_media(&origin.project, path).is_none(), "{path}");
        }
        assert_eq!(relative_media("C:\\work\\project", "C:\\work\\project\\clip.mp4").as_deref(), Some("clip.mp4"));
        let old = vec![Message::new(Role::Assistant, "```viz\nimage\nchart.png")];
        let mut origins = vec![];
        record_origins(&mut origins, &old, Some(origin.clone()));
        let mixed = vec![
            Message::new(Role::Assistant, "```viz\nimage\nchart.png\n```"),
            Message::new(Role::User, "next"),
            Message::new(Role::Assistant, "```viz\nvideo\nclip.mp4\n```"),
        ];
        record_origins(&mut origins, &mixed, Some(moved.clone()));
        assert_eq!(
            origins.iter().map(|record| record.origin.clone()).collect::<Vec<_>>(),
            vec![Some(origin.clone()), Some(moved.clone()), Some(moved.clone())]
        );
        record_origins(&mut origins, &mixed[..1], Some(moved));
        assert_eq!(origins.len(), 1);
        record_origins(&mut origins, &mixed, Some(origin.clone()));
        assert_eq!(origins[2].origin.as_ref(), Some(&origin));
    }

    #[test]
    fn local_assets_and_limits() {
        let root = std::env::temp_dir().join(format!("nucli-media-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("image with spaces.png");
        image::RgbImage::new(32, 24).save(&path).unwrap();
        assert_eq!(resolve("image with spaces.png", std::slice::from_ref(&root)), path.canonicalize().ok());
        assert!(picture(&path).is_some());
        assert!(resolve(path.to_str().unwrap(), &[]).is_none());
        assert!(resolve("https://example.com/image.png", std::slice::from_ref(&root)).is_none());
        assert!(resolve("missing.png", std::slice::from_ref(&root)).is_none());
        std::fs::write(&path, b"invalid").unwrap();
        assert!(picture(&path).is_none());
        image::RgbImage::new(4097, 1).save(&path).unwrap();
        assert!(picture(&path).is_none());
        assert!(resolve("/etc/hosts", std::slice::from_ref(&root)).is_none());
        #[cfg(unix)]
        {
            let link = root.join("outside.png");
            std::os::unix::fs::symlink("/etc/hosts", &link).unwrap();
            assert!(resolve("outside.png", std::slice::from_ref(&root)).is_none());
            std::fs::remove_file(link).unwrap();
        }
        assert!(resolve("../nucli-media-outside.png", std::slice::from_ref(&root)).is_none());
        std::fs::File::create(&path).unwrap().set_len(17 * 1024 * 1024).unwrap();
        assert!(picture(&path).is_none());
        std::fs::File::create(&path).unwrap().set_len(512 * 1024 * 1024 + 1).unwrap();
        assert!(resolve(path.to_str().unwrap(), std::slice::from_ref(&root)).is_none());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn decoder_fallback_and_duration_limits() {
        let alive = AtomicBool::new(true);
        assert!(output("nucli-missing-media-backend", &[], 128, &alive).is_none());
        for malformed in [b"NaN".as_slice(), b"inf", b"-1", b"0", b"86401", b"garbage"] {
            assert!(parse_duration(malformed).is_none());
        }
        assert_eq!(parse_duration(b"12.5\n"), Some(12.5));
    }

    #[test]
    fn synthetic_video_frames() {
        let Some(path) = std::env::var_os("NUCLI_TEST_VIDEO") else { return };
        let path = PathBuf::from(path);
        let alive = AtomicBool::new(true);
        assert!(duration(&path, &alive).unwrap() >= 2.);
        let first = frame(&path, 0., &alive).unwrap();
        let next = frame(&path, 0.125, &alive).unwrap();
        let seek = frame(&path, 1.5, &alive).unwrap();
        assert_ne!(first.bytes, next.bytes);
        assert_ne!(next.bytes, seek.bytes);
        assert_eq!(frame(&path, 0., &alive).unwrap().bytes, first.bytes);
        let alive = Arc::new(AtomicBool::new(true));
        let cancellation = alive.clone();
        let start = Instant::now();
        let worker = std::thread::spawn(move || {
            output(
                "ffmpeg",
                &[
                    "-nostdin",
                    "-v",
                    "error",
                    "-re",
                    "-stream_loop",
                    "-1",
                    "-i",
                    path.to_str().unwrap(),
                    "-f",
                    "null",
                    "-",
                ],
                128,
                &cancellation,
            )
        });
        std::thread::sleep(Duration::from_millis(200));
        alive.store(false, Ordering::Relaxed);
        assert!(worker.join().unwrap().is_none());
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
