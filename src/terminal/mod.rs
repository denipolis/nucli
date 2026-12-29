pub mod find;
pub use nucli_core::terminal::keys;
pub mod links;
pub mod snapshot;
#[cfg(test)]
pub mod still;
pub mod view;
mod viewport;

use std::io::{Read, Write};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, CursorStyle, NamedColor, Processor, Rgb};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};

pub const LIFTS_PROMPT: bool = cfg!(windows);

pub enum Event {
    Wakeup,
    Title(Option<String>),
    Bell,
    Notify(String),
    Clipboard(String),
    Exit(Option<u32>),
}

pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub clear_env: bool,
    pub remove_env: Vec<String>,
    pub cwd: PathBuf,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct GridSize {
    pub cols: usize,
    pub rows: usize,
    pub cell_width: f32,
    pub cell_height: f32,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

#[cfg(test)]
fn pty_system(launch: &Launch) -> Box<dyn portable_pty::PtySystem + Send> {
    let still = launch.args.iter().chain([&launch.program]).any(|word| word.contains(still::PROGRAM));
    if still { Box::new(still::System) } else { native_pty_system() }
}

#[cfg(not(test))]
fn pty_system(_: &Launch) -> Box<dyn portable_pty::PtySystem + Send> {
    native_pty_system()
}

impl GridSize {
    fn pty(&self) -> PtySize {
        PtySize {
            rows: self.rows as u16,
            cols: self.cols as u16,
            pixel_width: (self.cols as f32 * self.cell_width) as u16,
            pixel_height: (self.rows as f32 * self.cell_height) as u16,
        }
    }

    fn window(&self) -> WindowSize {
        WindowSize {
            num_lines: self.rows as u16,
            num_cols: self.cols as u16,
            cell_width: self.cell_width as u16,
            cell_height: self.cell_height as u16,
        }
    }
}

type Writer = Arc<Mutex<Box<dyn Write + Send>>>;

#[derive(Clone)]
pub struct Listener {
    events: UnboundedSender<Event>,
    writer: Writer,
    colors: Arc<Mutex<Vec<Rgb>>>,
    size: Arc<Mutex<GridSize>>,
    pending: Arc<AtomicBool>,
}

impl Listener {
    fn write(&self, text: &str) {
        self.write_bytes(text.as_bytes());
    }

    fn write_bytes(&self, bytes: &[u8]) -> bool {
        self.writer.lock().is_ok_and(|mut writer| {
            let written = writer.write_all(bytes);
            let flushed = writer.flush();
            written.is_ok() && flushed.is_ok()
        })
    }

    fn wakeup(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            let _ = self.events.unbounded_send(Event::Wakeup);
        }
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        match event {
            TermEvent::Title(title) => {
                let _ = self.events.unbounded_send(Event::Title(Some(title)));
            }
            TermEvent::ResetTitle => {
                let _ = self.events.unbounded_send(Event::Title(None));
            }
            TermEvent::Bell => {
                let _ = self.events.unbounded_send(Event::Bell);
            }
            TermEvent::ClipboardStore(_, text) => {
                let _ = self.events.unbounded_send(Event::Clipboard(text));
            }
            TermEvent::PtyWrite(text) => self.write(&text),
            TermEvent::ColorRequest(index, format) => {
                let color = self.colors.lock().ok().and_then(|colors| colors.get(index).copied());
                if let Some(color) = color {
                    self.write(&format(color));
                }
            }
            TermEvent::TextAreaSizeRequest(format) => {
                let size = self.size.lock().map(|size| size.window()).ok();
                if let Some(size) = size {
                    self.write(&format(size));
                }
            }
            _ => {}
        }
    }
}

pub struct Activity {
    pub last_output: AtomicU64,
    pub busy_since: AtomicU64,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub use nucli_core::terminal::Feed;
use nucli_core::uplink::wire::Key;

pub type Tap = Box<dyn FnMut(&Feed) -> bool + Send>;

pub type Requests = Box<dyn Fn(Request) -> bool + Send>;

pub enum Request {
    Input(Vec<u8>),
    Resize { cols: usize, rows: usize, used: bool },
    Hide,
    Clear,
}

enum Work {
    Output(Vec<u8>),
    Eof,
    Watch(Tap, usize),
}

type Taps = Arc<Mutex<Vec<(Tap, bool)>>>;
type Copies = Arc<Mutex<Vec<(Tap, usize)>>>;

const COPY: usize = 1048576;
const QUEUE: usize = 16;

fn tee(taps: &Taps, feed: Feed) {
    if let Ok(mut taps) = taps.lock()
        && !taps.is_empty()
    {
        taps.retain_mut(|(tap, _)| tap(&feed));
    }
}

fn reattach_after_alternate(term: &Term<Listener>, taps: &Taps, waiting: &mut Vec<(Tap, usize)>) {
    if term.mode().contains(TermMode::ALT_SCREEN) {
        return;
    }
    let Ok(mut taps) = taps.lock() else { return };
    if taps.iter().any(|(_, partial)| *partial) {
        let (partial, full): (Vec<_>, Vec<_>) = taps.drain(..).partition(|(_, partial)| *partial);
        *taps = full;
        waiting.extend(partial.into_iter().map(|(tap, _)| (tap, COPY)));
    }
}

enum Backend {
    Pty {
        master: Box<dyn MasterPty + Send>,
        killer: Box<dyn ChildKiller + Send + Sync>,
        work: std::sync::mpsc::SyncSender<Work>,
        taps: Taps,
        local: Option<GridSize>,
        votes: Vec<(Key, (usize, usize))>,
        user: Option<Key>,
    },
    Mirror {
        requests: Requests,
        requested: Option<(usize, usize)>,
        claimed: bool,
        taps: Taps,
        copies: Copies,
        votes: Vec<(Key, (usize, usize))>,
    },
}

fn smallest(votes: &[(Key, (usize, usize))]) -> Option<(usize, usize)> {
    votes.iter().map(|(_, size)| *size).reduce(|a, b| (a.0.min(b.0), a.1.min(b.1)))
}

fn copy_to(mut tap: Tap, term: &Term<Listener>, budget: usize) -> Option<Tap> {
    let (cols, rows) = (term.columns(), term.screen_lines());
    let data = snapshot::snapshot(term, budget);
    (tap(&Feed::Start { cols, rows }) && tap(&Feed::Bytes { local: false, data })).then_some(tap)
}

fn relay(taps: &Taps, feed: &Feed) {
    let Ok(mut taps) = taps.lock() else { return };
    if matches!(feed, Feed::Start { .. }) {
        taps.iter_mut().for_each(|(_, started)| *started = true);
    }
    taps.retain_mut(|(tap, started)| !*started || tap(feed));
}

pub struct Terminal {
    pub term: Arc<FairMutex<Term<Listener>>>,
    listener: Listener,
    backend: Backend,
    pub pid: Option<u32>,
    anchor: Arc<AtomicBool>,
    at_bottom: bool,
    history: usize,
    cursor: CursorStyle,
    pub activity: Arc<Activity>,
    size: GridSize,
    local: Processor,
}

const HISTORY: usize = 10000;

fn config(history: usize, cursor: CursorStyle) -> Config {
    Config { scrolling_history: history, kitty_keyboard: true, default_cursor_style: cursor, ..Config::default() }
}

impl Terminal {
    pub fn spawn(
        launch: Launch,
        size: GridSize,
        cursor: CursorStyle,
    ) -> anyhow::Result<(Terminal, UnboundedReceiver<Event>)> {
        let pair = pty_system(&launch).openpty(size.pty())?;
        let mut command = CommandBuilder::new(&launch.program);
        command.args(&launch.args);
        if launch.clear_env {
            command.env_clear();
        }
        for key in &launch.remove_env {
            command.env_remove(key);
        }
        for (key, value) in &launch.env {
            command.env(key, value);
        }
        command.cwd(&launch.cwd);
        let child = pair.slave.spawn_command(command)?;
        drop(pair.slave);
        let pid = child.process_id();
        let killer = child.clone_killer();
        let reader = pair.master.try_clone_reader()?;
        let writer: Writer = Arc::new(Mutex::new(pair.master.take_writer()?));
        let (sender, receiver) = unbounded();
        let listener = Listener {
            events: sender.clone(),
            writer,
            colors: Arc::new(Mutex::new(Vec::new())),
            size: Arc::new(Mutex::new(size)),
            pending: Arc::new(AtomicBool::new(false)),
        };
        let term = Arc::new(FairMutex::new(Term::new(config(HISTORY, cursor), &size, listener.clone())));
        let anchor = Arc::new(AtomicBool::new(false));
        let activity = Arc::new(Activity { last_output: AtomicU64::new(0), busy_since: AtomicU64::new(0) });
        let taps: Taps = Arc::new(Mutex::new(Vec::new()));
        let work = spawn_reader(reader, term.clone(), listener.clone(), anchor.clone(), activity.clone(), taps.clone());
        spawn_waiter(child, sender);
        Ok((
            Terminal {
                term,
                listener,
                backend: Backend::Pty {
                    master: pair.master,
                    killer,
                    work,
                    taps,
                    local: None,
                    votes: Vec::new(),
                    user: None,
                },
                pid,
                anchor,
                at_bottom: true,
                history: HISTORY,
                cursor,
                activity,
                size,
                local: Processor::new(),
            },
            receiver,
        ))
    }

    pub fn mirror(
        size: GridSize,
        cursor: CursorStyle,
        requests: Requests,
    ) -> (Terminal, UnboundedReceiver<Event>, std::sync::mpsc::Sender<Feed>) {
        let (sender, receiver) = unbounded();
        let listener = Listener {
            events: sender,
            writer: Arc::new(Mutex::new(Box::new(std::io::sink()))),
            colors: Arc::new(Mutex::new(Vec::new())),
            size: Arc::new(Mutex::new(size)),
            pending: Arc::new(AtomicBool::new(false)),
        };
        let term = Arc::new(FairMutex::new(Term::new(config(HISTORY, cursor), &size, listener.clone())));
        let activity = Arc::new(Activity { last_output: AtomicU64::new(0), busy_since: AtomicU64::new(0) });
        let taps: Taps = Default::default();
        let copies: Copies = Default::default();
        let feeds = spawn_mirror(term.clone(), listener.clone(), activity.clone(), taps.clone(), copies.clone());
        let terminal = Terminal {
            term,
            listener,
            backend: Backend::Mirror { requests, requested: None, claimed: false, taps, copies, votes: Vec::new() },
            pid: None,
            anchor: Arc::new(AtomicBool::new(false)),
            at_bottom: true,
            history: HISTORY,
            cursor,
            activity,
            size,
            local: Processor::new(),
        };
        (terminal, receiver, feeds)
    }

    pub fn size(&self) -> GridSize {
        self.listener.size.lock().map(|size| *size).unwrap_or(self.size)
    }

    pub fn anchor_prompt(&self, on: bool) {
        self.anchor.store(on && self.at_bottom, Ordering::Release);
    }

    pub fn set_prompt_at_bottom(&mut self, at_bottom: bool, shell_in_front: bool) {
        if self.at_bottom == at_bottom {
            return;
        }
        self.at_bottom = at_bottom;
        self.anchor_prompt(shell_in_front);
    }

    pub fn prompt_lift(&self) -> usize {
        if !LIFTS_PROMPT || !self.anchor.load(Ordering::Acquire) {
            return 0;
        }
        let term = self.term.lock();
        if term.mode().contains(TermMode::ALT_SCREEN) || term.grid().display_offset() != 0 {
            return 0;
        }
        blank_rows_below(&term)
    }

    pub fn write(&mut self, bytes: &[u8]) {
        self.dispatch(bytes);
    }

    pub fn dispatch(&mut self, bytes: &[u8]) -> bool {
        if let Backend::Mirror { requests, .. } = &mut self.backend {
            return requests(Request::Input(bytes.to_vec()));
        }
        self.listener.write_bytes(bytes)
    }

    pub fn write_remote(&mut self, bytes: &[u8], typing: bool) {
        if typing {
            let mut term = self.term.lock();
            term.scroll_display(Scroll::Bottom);
            term.selection = None;
        }
        self.dispatch(bytes);
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        let mut term = self.term.lock();
        self.local.advance(&mut *term, bytes);
        if let Backend::Pty { taps, .. } = &self.backend {
            tee(taps, Feed::Bytes { local: true, data: bytes.to_vec() });
        }
    }

    pub fn copy(&self, tap: Tap, budget: usize) {
        match &self.backend {
            Backend::Pty { .. } => self.watch(tap, budget),
            Backend::Mirror { copies, .. } => {
                if let Ok(mut copies) = copies.lock() {
                    copies.push((tap, budget));
                }
            }
        }
    }

    pub fn watch(&self, tap: Tap, budget: usize) {
        match &self.backend {
            Backend::Pty { work, .. } => {
                let _ = work.send(Work::Watch(tap, budget));
            }
            Backend::Mirror { taps, .. } => {
                if let Ok(mut taps) = taps.lock() {
                    taps.push((tap, false));
                }
            }
        }
    }

    pub fn set_colors(&self, colors: Vec<Rgb>) {
        if let Ok(mut current) = self.listener.colors.lock() {
            *current = colors;
        }
    }

    pub fn set_cursor(&mut self, cursor: CursorStyle) {
        self.cursor = cursor;
        self.term.lock().set_options(config(self.history, cursor));
    }

    pub fn set_history(&mut self, history: usize) {
        self.history = history;
        self.term.lock().set_options(config(history, self.cursor));
    }

    pub fn take_wakeup(&self) {
        self.listener.pending.store(false, Ordering::Release);
    }

    pub fn resize(&mut self, size: GridSize, active: bool) {
        match &mut self.backend {
            Backend::Mirror { requests, requested, claimed, .. } => {
                self.size = size;
                let used = active && !*claimed;
                if (used || *requested != Some((size.cols, size.rows)))
                    && size.cols >= 2
                    && size.rows >= 1
                    && requests(Request::Resize { cols: size.cols, rows: size.rows, used })
                {
                    *requested = Some((size.cols, size.rows));
                    *claimed |= used;
                }
            }
            Backend::Pty { local, user, .. } => {
                if local.replace(size).is_none() && active {
                    *user = None;
                }
                self.agree();
            }
        }
    }

    pub fn set_votes(&mut self, sizes: Vec<(Key, (usize, usize))>) {
        let sizes: Vec<(Key, (usize, usize))> =
            sizes.into_iter().map(|(key, (cols, rows))| (key, (cols.clamp(2, 500), rows.clamp(1, 200)))).collect();
        match &mut self.backend {
            Backend::Pty { votes, .. } => *votes = sizes,
            Backend::Mirror { requests, requested, votes, .. } => {
                let before = std::mem::replace(votes, sizes);
                if requested.is_none() && *votes != before {
                    requests(match smallest(votes) {
                        Some((cols, rows)) => Request::Resize { cols, rows, used: false },
                        None => Request::Hide,
                    });
                }
            }
        }
        self.agree();
    }

    pub fn claim(&mut self) -> bool {
        let before = self.size();
        match &mut self.backend {
            Backend::Mirror { requests, requested: Some((cols, rows)), .. } => {
                let grid = {
                    let term = self.term.lock();
                    (term.columns(), term.screen_lines())
                };
                if grid != (*cols, *rows) {
                    requests(Request::Resize { cols: *cols, rows: *rows, used: true });
                }
                false
            }
            Backend::Pty { local: Some(_), user, .. } if user.is_some() => {
                *user = None;
                self.agree();
                self.size() != before
            }
            _ => false,
        }
    }

    pub fn claim_for(&mut self, key: Key) {
        if let Backend::Mirror { requests, votes, .. } = &self.backend {
            if let Some((_, (cols, rows))) = votes.iter().find(|(voter, _)| *voter == key) {
                requests(Request::Resize { cols: *cols, rows: *rows, used: true });
            }
            return;
        }
        if let Backend::Pty { votes, user, .. } = &mut self.backend
            && *user != Some(key)
            && votes.iter().any(|(voter, _)| *voter == key)
        {
            *user = Some(key);
            self.agree();
        }
    }

    pub fn hide(&mut self) {
        match &mut self.backend {
            Backend::Pty { local, .. } => {
                if local.take().is_some() {
                    self.agree();
                }
            }
            Backend::Mirror { requests, requested, claimed, votes, .. } => {
                *claimed = false;
                if requested.take().is_some() {
                    requests(match smallest(votes) {
                        Some((cols, rows)) => Request::Resize { cols, rows, used: false },
                        None => Request::Hide,
                    });
                }
            }
        }
    }

    pub fn revote(&mut self) {
        if let Backend::Mirror { requested, .. } = &mut self.backend {
            *requested = None;
        }
    }

    fn agree(&mut self) {
        let Backend::Pty { local, votes, user, .. } = &self.backend else { return };
        let remote = |(cols, rows): (usize, usize)| GridSize { cols, rows, ..self.size };
        let used = votes.iter().find(|(key, _)| Some(*key) == *user).map(|(_, size)| remote(*size));
        if let Some(size) = used.or(*local).or_else(|| smallest(votes).map(remote)) {
            self.apply_size(size);
        }
    }

    fn apply_size(&mut self, size: GridSize) {
        let Backend::Pty { master, taps, .. } = &self.backend else { return };
        let current = self.size();
        if (size.cols, size.rows) == (current.cols, current.rows) && size == self.size || size.cols < 2 || size.rows < 1
        {
            return;
        }
        let grew = size.rows.saturating_sub(current.rows);
        self.size = size;
        if let Ok(mut shared) = self.listener.size.lock() {
            *shared = size;
        }
        let _ = master.resize(size.pty());
        let mut term = self.term.lock();
        term.resize(size);
        tee(taps, Feed::Size { cols: size.cols, rows: size.rows });
        let anchored = !LIFTS_PROMPT && self.anchor.load(Ordering::Acquire);
        if grew > 0 && anchored && !term.mode().contains(TermMode::ALT_SCREEN) {
            let cursor = term.grid().cursor.point;
            let below = size.rows as i32 - 1 - cursor.line.0;
            let blank = (cursor.line.0 + 1..size.rows as i32).all(|line| {
                let row = &term.grid()[Line(line)];
                (0..size.cols).all(|col| row[Column(col)].c == ' ')
            });
            if below > 0 && blank {
                let shift = format!("\x1b[{below}T\x1b[{below}B");
                self.local.advance(&mut *term, shift.as_bytes());
                tee(taps, Feed::Bytes { local: true, data: shift.into_bytes() });
            }
        }
    }

    pub fn kill(&mut self) {
        if let Backend::Pty { killer, .. } = &mut self.backend {
            let _ = killer.kill();
        }
    }

    pub fn foreground_pid(&self) -> Option<u32> {
        let Backend::Pty { master, .. } = &self.backend else { return None };
        #[cfg(unix)]
        {
            master.process_group_leader().filter(|pid| *pid > 0).map(|pid| pid as u32).or(self.pid)
        }
        #[cfg(not(unix))]
        {
            let _ = master;
            self.pid
        }
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    pub fn scroll(&self, scroll: Scroll) {
        self.term.lock().scroll_display(scroll);
    }

    pub fn clear(&mut self) {
        if let Backend::Mirror { requests, .. } = &self.backend {
            requests(Request::Clear);
            return;
        }
        let mut term = self.term.lock();
        term.grid_mut().clear_history();
        let mut sent = b"\x1b[3J".to_vec();
        if !term.mode().contains(TermMode::ALT_SCREEN) {
            self.local.advance(&mut *term, b"\x1b[H\x1b[2J");
            sent.extend_from_slice(b"\x1b[H\x1b[2J");
        }
        if let Backend::Pty { taps, .. } = &self.backend {
            tee(taps, Feed::Bytes { local: true, data: sent });
        }
        drop(term);
        self.listener.write_bytes(b"\x0c");
    }

    pub fn text(&self, last_lines: usize) -> String {
        let term = self.term.lock();
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return String::new();
        }
        let grid = term.grid();
        let top = -(grid.history_size() as i32);
        let bottom = grid.cursor.point.line.0 - 1;
        let mut lines: Vec<String> = Vec::new();
        for line in top..=bottom {
            let row = &grid[Line(line)];
            let text: String = (0..grid.columns()).map(|col| row[Column(col)].c).collect();
            lines.push(text.trim_end().to_string());
        }
        clean_output(lines, last_lines)
    }

    pub fn screen_lines(&self) -> Vec<String> {
        nucli_core::prompt::lines(&self.term.lock())
    }

    pub fn draft(&self, agent: &str) -> Option<String> {
        nucli_core::prompt::draft(&self.term.lock(), agent)
    }

    pub fn marked(&self, row: usize) -> Option<Range<usize>> {
        let term = self.term.lock();
        if row >= term.screen_lines() {
            return None;
        }
        let cells = &term.grid()[Line(row as i32)];
        let marked = |column: usize| {
            let cell = &cells[Column(column)];
            cell.flags.contains(Flags::INVERSE) || cell.bg != Color::Named(NamedColor::Background)
        };
        let start = (0..term.columns()).find(|&column| marked(column))?;
        let end = (start..term.columns()).find(|&column| !marked(column)).unwrap_or(term.columns());
        Some(start..end)
    }

    pub fn selection_text(&self) -> Option<String> {
        self.term.lock().selection_to_string().filter(|text| !text.is_empty())
    }

    pub fn cursor_line(&self) -> Point {
        self.term.lock().grid().cursor.point
    }
}

pub const RESTORED_MARK: &str = "── restored ──";

fn clean_output(mut lines: Vec<String>, last_lines: usize) -> String {
    lines.retain(|line| line != RESTORED_MARK);
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    let first = lines.iter().position(|line| !line.is_empty()).unwrap_or(lines.len());
    let start = first.max(lines.len().saturating_sub(last_lines));
    lines[start..].join("\n")
}

pub fn cursor_style(shape: crate::settings::CursorShape, blinking: bool) -> CursorStyle {
    let shape = match shape {
        crate::settings::CursorShape::Block => CursorShape::Block,
        crate::settings::CursorShape::Bar => CursorShape::Beam,
        crate::settings::CursorShape::Underline => CursorShape::Underline,
    };
    CursorStyle { shape, blinking }
}

fn spawn_reader(
    mut reader: Box<dyn Read + Send>,
    term: Arc<FairMutex<Term<Listener>>>,
    listener: Listener,
    anchor: Arc<AtomicBool>,
    activity: Arc<Activity>,
    taps: Taps,
) -> std::sync::mpsc::SyncSender<Work> {
    let (work, received) = sync_channel::<Work>(QUEUE);
    let output = work.clone();
    std::thread::spawn(move || {
        let mut buffer = vec![0u8; 65536];
        while let Ok(count @ 1..) = reader.read(&mut buffer) {
            if output.send(Work::Output(buffer[..count].to_vec())).is_err() {
                return;
            }
        }
        let _ = output.send(Work::Eof);
    });
    std::thread::spawn(move || {
        let mut processor: Processor = Processor::new();
        let mut first = true;
        let mut scanner = Scanner::default();
        let mut waiting: Vec<(Tap, usize)> = Vec::new();
        loop {
            let next = match processor.sync_timeout().sync_timeout() {
                Some(deadline) => received.recv_timeout(deadline.saturating_duration_since(Instant::now())),
                None => received.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match next {
                Ok(Work::Output(chunk)) => {
                    let now = now_ms();
                    let last = activity.last_output.swap(now, Ordering::AcqRel);
                    if now.saturating_sub(last) > 1500 {
                        activity.busy_since.store(now, Ordering::Release);
                    }
                    for text in scanner.notifications(&chunk) {
                        let _ = listener.events.unbounded_send(Event::Notify(text));
                    }
                    let mut term = term.lock();
                    let data = if !LIFTS_PROMPT && anchor.load(Ordering::Acquire) {
                        anchor_bottom(&chunk, term.mode().contains(TermMode::ALT_SCREEN), first)
                    } else {
                        chunk
                    };
                    processor.advance(&mut *term, &data);
                    tee(&taps, Feed::Bytes { local: false, data });
                    reattach_after_alternate(&term, &taps, &mut waiting);
                    first = false;
                    drop(term);
                    listener.wakeup();
                }
                Ok(Work::Watch(tap, budget)) => waiting.push((tap, budget)),
                Ok(Work::Eof) | Err(RecvTimeoutError::Timeout) => {
                    let mut term = term.lock();
                    processor.stop_sync(&mut *term);
                    tee(&taps, Feed::Flush);
                    reattach_after_alternate(&term, &taps, &mut waiting);
                    drop(term);
                    listener.wakeup();
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if !waiting.is_empty() && processor.sync_timeout().sync_timeout().is_none() {
                let term = term.lock();
                let alternate = term.mode().contains(TermMode::ALT_SCREEN);
                for (tap, budget) in waiting.drain(..) {
                    if let Some(tap) = copy_to(tap, &term, budget)
                        && let Ok(mut taps) = taps.lock()
                    {
                        taps.push((tap, alternate));
                    }
                }
            }
        }
    });
    work
}

fn spawn_mirror(
    term: Arc<FairMutex<Term<Listener>>>,
    listener: Listener,
    activity: Arc<Activity>,
    taps: Taps,
    copies: Copies,
) -> std::sync::mpsc::Sender<Feed> {
    let (sizing, own) = (listener.clone(), term.clone());
    nucli_core::terminal::spawn_mirror(
        term,
        move |term, cols, rows| resize_mirror(term, &sizing, cols, rows),
        move |feed| {
            if matches!(feed, Feed::Bytes { local: false, .. }) {
                activity.last_output.store(now_ms(), Ordering::Release);
            }
            relay(&taps, feed);
            if matches!(feed, Feed::Flush)
                && let Ok(mut copies) = copies.lock()
            {
                let copied = copies.drain(..).filter_map(|(tap, budget)| copy_to(tap, &own.lock(), budget));
                let copied: Vec<(Tap, bool)> = copied.map(|tap| (tap, true)).collect();
                if let Ok(mut taps) = taps.lock() {
                    taps.extend(copied);
                }
            }
            listener.wakeup();
        },
    )
}

fn resize_mirror(term: &mut Term<Listener>, listener: &Listener, cols: usize, rows: usize) {
    let Ok(mut size) = listener.size.lock() else { return };
    *size = GridSize { cols: cols.clamp(2, 500), rows: rows.clamp(1, 200), ..*size };
    term.resize(*size);
}

fn blank_rows_below<T>(term: &Term<T>) -> usize {
    let rows = term.screen_lines() as i32;
    let cursor = term.grid().cursor.point.line.0;
    let last = (cursor + 1..rows)
        .rev()
        .find(|line| {
            let row = &term.grid()[Line(*line)];
            (0..term.columns()).any(|column| row[Column(column)].c != ' ')
        })
        .unwrap_or(cursor);
    (rows - 1 - last).max(0) as usize
}

fn spawn_waiter(mut child: Box<dyn portable_pty::Child + Send + Sync>, sender: UnboundedSender<Event>) {
    std::thread::spawn(move || {
        let code = child.wait().ok().map(|status| status.exit_code());
        let _ = sender.unbounded_send(Event::Exit(code));
    });
}

pub fn anchor_bottom(chunk: &[u8], mut alternate: bool, first: bool) -> Vec<u8> {
    const HOME: &[u8] = b"\x1b[999;1H";
    let mut out = Vec::with_capacity(chunk.len() + 16);
    if first && !alternate {
        out.extend_from_slice(HOME);
    }
    let mut index = 0;
    while index < chunk.len() {
        if chunk[index] == 0x1b && chunk.get(index + 1) == Some(&b'[') {
            let start = index;
            let mut end = index + 2;
            while end < chunk.len() && !(0x40..=0x7e).contains(&chunk[end]) {
                end += 1;
            }
            if end >= chunk.len() {
                out.extend_from_slice(&chunk[start..]);
                break;
            }
            let params = &chunk[start + 2..end];
            let last = chunk[end];
            out.extend_from_slice(&chunk[start..=end]);
            if (last == b'h' || last == b'l') && matches!(params, b"?1049" | b"?1047" | b"?47") {
                alternate = last == b'h';
            } else if last == b'J' && params == b"2" && !alternate {
                out.extend_from_slice(HOME);
            }
            index = end + 1;
        } else {
            out.push(chunk[index]);
            index += 1;
        }
    }
    out
}

#[derive(Default)]
struct Scanner {
    partial: Vec<u8>,
}

impl Scanner {
    fn notifications(&mut self, chunk: &[u8]) -> Vec<String> {
        let mut found = Vec::new();
        let mut data = std::mem::take(&mut self.partial);
        data.extend_from_slice(chunk);
        let mut index = 0;
        while let Some(offset) = find(&data[index..], b"\x1b]") {
            let start = index + offset + 2;
            let Some(end) = data[start..].iter().position(|byte| *byte == 0x07 || *byte == 0x1b).map(|end| start + end)
            else {
                if data.len() - start < 512 {
                    self.partial = data[index + offset..].to_vec();
                }
                break;
            };
            let body = String::from_utf8_lossy(&data[start..end]);
            if let Some(text) = body.strip_prefix("777;notify;") {
                found.push(text.replacen(';', ": ", 1));
            } else if let Some(text) = body.strip_prefix("9;")
                && !text.starts_with("4;")
            {
                found.push(text.to_string());
            }
            index = end + 1;
        }
        found
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn run(program: &str, args: &[&str]) -> (Terminal, UnboundedReceiver<Event>) {
        let launch = Launch {
            program: program.into(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
            env: Vec::new(),
            clear_env: false,
            remove_env: Vec::new(),
            cwd: std::env::temp_dir(),
        };
        let size = GridSize { cols: 80, rows: 24, cell_width: 8.0, cell_height: 16.0 };
        let spawned = Terminal::spawn(launch, size, CursorStyle::default()).expect("the shell starts");
        spawned.0.anchor_prompt(true);
        spawned
    }

    fn screen(terminal: &Terminal) -> String {
        terminal.screen_lines().join("\n")
    }

    fn wait_for(terminal: &Terminal, text: &str) {
        let start = std::time::Instant::now();
        while !screen(terminal).contains(text) {
            let waited = start.elapsed() > std::time::Duration::from_secs(30);
            assert!(!waited, "no {text:?} on screen:\n{}", screen(terminal));
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn an_interactive_shell_shows_output_and_takes_input() {
        let (mut terminal, _events) = if cfg!(windows) { run("cmd.exe", &[]) } else { run("/bin/sh", &[]) };
        terminal.write(b"echo nucli-typed\r\n");
        wait_for(&terminal, "nucli-typed");
        terminal.kill();
    }

    #[test]
    fn counts_the_blank_rows_under_the_content() {
        let size = GridSize { cols: 20, rows: 10, cell_width: 8.0, cell_height: 16.0 };
        let blank_rows = |bytes: &[u8]| {
            let mut term = Term::new(Config::default(), &size, alacritty_terminal::event::VoidListener);
            Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new().advance(&mut term, bytes);
            blank_rows_below(&term)
        };
        assert_eq!(blank_rows(b""), 9);
        assert_eq!(blank_rows(b"one\r\ntwo"), 8);
        assert_eq!(blank_rows(b"\x1b[5;1Hx\x1b[1;1H"), 5);
        assert_eq!(blank_rows(b"\x1b[10;1Hx"), 0);
    }

    #[test]
    fn a_shell_resized_while_starting_still_shows_output() {
        let (mut terminal, _events) = if cfg!(windows) { run("cmd.exe", &[]) } else { run("/bin/sh", &[]) };
        terminal.resize(GridSize { cols: 160, rows: 45, cell_width: 8.0, cell_height: 16.0 }, true);
        terminal.write(b"echo nucli-resized\r\n");
        wait_for(&terminal, "nucli-resized");
        terminal.kill();
    }

    #[cfg(unix)]
    #[test]
    fn remote_viewers_preserve_the_visible_host_grid() {
        let (mut terminal, _events) = run("/bin/sh", &["-c", "sleep 30"]);
        let size = |terminal: &Terminal| (terminal.size().cols, terminal.size().rows);
        let local = GridSize { cols: 120, rows: 40, cell_width: 8.0, cell_height: 16.0 };
        terminal.resize(local, true);
        terminal.feed(&b"scrollback\r\n".repeat(100));
        terminal.scroll(Scroll::Delta(10));
        let (sent, received) = channel();
        terminal.watch(Box::new(move |feed| sent.send(feed.clone()).is_ok()), COPY);
        assert!(matches!(
            received.recv_timeout(std::time::Duration::from_secs(5)).unwrap(),
            Feed::Start { cols: 120, rows: 40 }
        ));
        assert!(matches!(received.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), Feed::Bytes { .. }));
        let (phone, desktop) = ([1; 32], [2; 32]);
        for votes in [vec![(phone, (80, 20))], Vec::new(), vec![(phone, (90, 50)), (desktop, (100, 25))]] {
            terminal.set_votes(votes);
            assert_eq!(size(&terminal), (120, 40));
            assert_eq!(terminal.term.lock().grid().display_offset(), 10);
        }
        assert!(received.try_recv().is_err());
        terminal.hide();
        assert_eq!(size(&terminal), (90, 25));
        terminal.set_votes(Vec::new());
        assert_eq!(size(&terminal), (90, 25));
        terminal.set_votes(vec![(phone, (80, 50))]);
        assert_eq!(size(&terminal), (80, 50));
        terminal.resize(local, true);
        assert_eq!(size(&terminal), (120, 40));
        terminal.kill();
    }

    #[cfg(unix)]
    #[test]
    fn the_computer_used_last_sets_the_size() {
        let (mut terminal, _events) = run("/bin/sh", &["-c", "sleep 30"]);
        let size = |terminal: &Terminal| (terminal.size().cols, terminal.size().rows);
        let local = GridSize { cols: 120, rows: 40, cell_width: 8.0, cell_height: 16.0 };
        let (phone, desktop) = ([1; 32], [2; 32]);
        terminal.resize(local, true);
        terminal.claim_for(desktop);
        terminal.set_votes(vec![(phone, (45, 30)), (desktop, (300, 12))]);
        assert_eq!(size(&terminal), (120, 40));
        terminal.claim_for(desktop);
        assert_eq!(size(&terminal), (300, 12));
        terminal.resize(GridSize { cols: 110, ..local }, true);
        assert_eq!(size(&terminal), (300, 12));
        assert!(terminal.claim());
        assert!(!terminal.claim());
        assert_eq!(size(&terminal), (110, 40));
        terminal.claim_for(desktop);
        terminal.set_votes(vec![(phone, (45, 30))]);
        assert_eq!(size(&terminal), (110, 40));
        terminal.set_votes(vec![(phone, (45, 30)), (desktop, (280, 12))]);
        assert_eq!(size(&terminal), (280, 12));
        terminal.hide();
        terminal.resize(local, false);
        assert_eq!(size(&terminal), (280, 12));
        terminal.hide();
        terminal.resize(local, true);
        assert_eq!(size(&terminal), (120, 40));
        terminal.kill();
    }

    #[test]
    fn a_mirror_claims_the_size_when_shown_and_when_used() {
        use std::sync::atomic::AtomicBool;
        let (sent, received) = channel();
        let online = Arc::new(AtomicBool::new(false));
        let reachable = online.clone();
        let size = GridSize { cols: 80, rows: 24, cell_width: 8.0, cell_height: 16.0 };
        let requests: Requests = Box::new(move |request| {
            let (reachable, used) =
                (reachable.load(Ordering::Acquire), matches!(request, Request::Resize { used: true, .. }));
            reachable && sent.send(used).is_ok()
        });
        let (mut mirror, _events, _feeds) = Terminal::mirror(size, CursorStyle::default(), requests);
        let wide = GridSize { cols: 200, ..size };
        mirror.resize(wide, true);
        online.store(true, Ordering::Release);
        mirror.resize(wide, false);
        mirror.resize(wide, true);
        mirror.resize(wide, true);
        mirror.revote();
        mirror.resize(wide, true);
        mirror.claim();
        mirror.resize(size, true);
        mirror.claim();
        mirror.hide();
        mirror.resize(size, true);
        assert_eq!(received.try_iter().collect::<Vec<_>>(), [false, true, false, true, false, false, true]);
    }

    #[cfg(unix)]
    #[test]
    fn remote_reports_preserve_host_scrollback_and_selection() {
        use alacritty_terminal::index::Side;
        use alacritty_terminal::selection::{Selection, SelectionType};

        let (mut terminal, _events) = run("/bin/sh", &["-c", "stty -echo; printf 'ready'; sleep 30"]);
        wait_for(&terminal, "ready");
        terminal.feed(&b"scrollback\r\n".repeat(100));
        terminal.scroll(Scroll::Delta(10));
        let mut selection = Selection::new(SelectionType::Simple, Point::new(Line(-10), Column(0)), Side::Left);
        selection.update(Point::new(Line(-10), Column(3)), Side::Right);
        terminal.term.lock().selection = Some(selection);
        for report in [b"\x1b[I".as_slice(), b"\x1b[O", b"\x1b[<0;3;4M"] {
            terminal.write_remote(report, false);
            assert_eq!(terminal.term.lock().grid().display_offset(), 10);
            assert_eq!(terminal.selection_text().as_deref(), Some("scro"));
        }
        terminal.write_remote(b"x", true);
        assert_eq!(terminal.term.lock().grid().display_offset(), 0);
        assert!(terminal.selection_text().is_none());
        terminal.kill();
    }

    #[cfg(unix)]
    #[test]
    fn an_unfinished_synchronized_update_still_reaches_the_screen() {
        let (mut terminal, _events) = run("/bin/sh", &["-c", "printf '\\033[?2026hnucli-synced'; sleep 40"]);
        wait_for(&terminal, "nucli-synced");
        terminal.kill();
    }

    #[cfg(unix)]
    #[test]
    fn a_mirror_follows_the_terminal_from_any_point() {
        let (mut terminal, _events) = run("/bin/sh", &[]);
        terminal.write(b"printf 'nucli-before\\n'\r");
        wait_for(&terminal, "nucli-before");
        let size = GridSize { cols: 80, rows: 24, cell_width: 8.0, cell_height: 16.0 };
        let (mirror, _mirror_events, feeds) = Terminal::mirror(size, CursorStyle::default(), Box::new(|_| true));
        terminal.watch(Box::new(move |feed| feeds.send(feed.clone()).is_ok()), COPY);
        terminal.write(b"printf '\\033[31mnucli-after\\033[0m\\n'\r");
        wait_for(&terminal, "nucli-after");
        terminal.resize(GridSize { cols: 50, rows: 12, cell_width: 8.0, cell_height: 16.0 }, true);
        terminal.write(b"printf 'nucli-resized\\n'\r");
        wait_for(&terminal, "nucli-resized");
        let start = std::time::Instant::now();
        while mirror.screen_lines() != terminal.screen_lines() || mirror.cursor_line() != terminal.cursor_line() {
            assert!(start.elapsed() < std::time::Duration::from_secs(10), "mirror differs:\n{}", screen(&mirror));
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(mirror.size().cols, 50);
        assert_eq!(mirror.text(100), terminal.text(100));
        terminal.kill();
    }

    #[test]
    fn a_mirror_hands_its_own_copy_on_without_asking_the_owner() {
        let size = GridSize { cols: 20, rows: 4, cell_width: 8.0, cell_height: 16.0 };
        let mirror = || Terminal::mirror(size, CursorStyle::default(), Box::new(|_| true));
        let ((near, _near_events, feeds), (far, _far_events, passed)) = (mirror(), mirror());
        let output = |text: &str| Feed::Bytes { local: false, data: text.as_bytes().to_vec() };
        feeds.send(Feed::Start { cols: 20, rows: 4 }).unwrap();
        feeds.send(output("one\r\ntwo\r\n\x1b[31mthree")).unwrap();
        near.copy(Box::new(move |feed| passed.send(feed.clone()).is_ok()), COPY);
        feeds.send(Feed::Flush).unwrap();
        feeds.send(output("\x1b[0m\r\nfour\r\nfive")).unwrap();
        wait_for(&far, "five");
        assert_eq!((far.text(10), far.cursor_line()), (near.text(10), near.cursor_line()));
        assert_eq!(far.text(10), "one\ntwo\nthree\nfour");
    }

    #[cfg(unix)]
    #[test]
    fn a_mirror_attached_during_a_full_screen_program_gets_the_shell_back() {
        let (mut terminal, _events) = run("/bin/sh", &[]);
        terminal.write(
            b"printf 'nucli-history\\n'; printf '\\033[?1049h\\033[2Jfu%s' ll; read -r _; printf '\\033[?1049l'\r",
        );
        wait_for(&terminal, "full");
        let size = GridSize { cols: 80, rows: 24, cell_width: 8.0, cell_height: 16.0 };
        let (mirror, _mirror_events, feeds) = Terminal::mirror(size, CursorStyle::default(), Box::new(|_| true));
        terminal.watch(Box::new(move |feed| feeds.send(feed.clone()).is_ok()), COPY);
        wait_for(&mirror, "full");
        terminal.write(b"\r");
        let start = std::time::Instant::now();
        while !screen(&mirror).contains("nucli-history") || mirror.screen_lines() != terminal.screen_lines() {
            assert!(
                start.elapsed() < std::time::Duration::from_secs(10),
                "mirror lost the shell:\n{}",
                screen(&mirror)
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        terminal.kill();
    }

    #[test]
    fn anchors_clears_outside_alternate_screen() {
        assert_eq!(anchor_bottom(b"a\x1b[2Jb", false, false), b"a\x1b[2J\x1b[999;1Hb".to_vec());
        assert_eq!(anchor_bottom(b"x", false, true), b"\x1b[999;1Hx".to_vec());
        assert_eq!(anchor_bottom(b"\x1b[?1049h\x1b[2J", false, false), b"\x1b[?1049h\x1b[2J".to_vec());
        assert_eq!(anchor_bottom(b"\x1b[2J", true, false), b"\x1b[2J".to_vec());
    }

    #[test]
    fn cleans_saved_output() {
        let lines = |items: &[&str]| items.iter().map(|item| item.to_string()).collect::<Vec<_>>();
        assert_eq!(clean_output(lines(&["", "", "a", RESTORED_MARK, "b", ""]), 100), "a\nb");
        assert_eq!(clean_output(lines(&["a", "b", "c"]), 2), "b\nc");
        assert_eq!(clean_output(lines(&["", RESTORED_MARK]), 10), "");
    }

    #[test]
    fn finds_notifications() {
        let mut scanner = Scanner::default();
        assert_eq!(scanner.notifications(b"\x1b]9;done\x07"), vec!["done".to_string()]);
        assert!(scanner.notifications(b"\x1b]9;4;1;50\x07").is_empty());
        assert!(scanner.notifications(b"\x1b]777;notify;Claude;").is_empty());
        assert_eq!(scanner.notifications(b"waiting\x1b\\"), vec!["Claude: waiting".to_string()]);
    }
}

#[cfg(all(test, unix))]
mod colors {
    use super::*;
    use alacritty_terminal::index::{Column, Line};
    use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

    #[test]
    fn a_live_terminal_keeps_ansi_colors_in_its_grid() {
        let launch = Launch {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "printf \'\\033[31mred\\033[0m \\033[38;2;10;200;30mtrue\\033[0m\'; sleep 30".into(),
            ],
            env: Vec::new(),
            clear_env: false,
            remove_env: Vec::new(),
            cwd: std::env::temp_dir(),
        };
        let size = GridSize { cols: 40, rows: 6, cell_width: 8.0, cell_height: 16.0 };
        let (mut terminal, _events) = Terminal::spawn(launch, size, CursorStyle::default()).unwrap();
        let start = std::time::Instant::now();
        loop {
            let (red, true_c) = {
                let term = terminal.term.lock();
                let row = &term.grid()[Line(0)];
                (row[Column(0)].fg, row[Column(5)].fg)
            };
            if red == Color::Named(NamedColor::Red) && true_c == Color::Spec(Rgb { r: 10, g: 200, b: 30 }) {
                break;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(15), "fg stayed {red:?} {true_c:?}");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        terminal.kill();
    }
}
