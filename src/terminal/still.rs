use std::collections::BTreeMap;
use std::io::{Read, Result, Write};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use portable_pty::{Child, ChildKiller, CommandBuilder, ExitStatus, MasterPty, PtyPair, PtySize, PtySystem, SlavePty};

pub const PROGRAM: &str = "nucli-still";

type Echo = Arc<Mutex<Option<Sender<Vec<u8>>>>>;

pub struct System;

struct Master {
    size: Mutex<PtySize>,
    echo: Echo,
    seat: Seat,
    screen: Mutex<Option<Receiver<Vec<u8>>>>,
}

struct Screen {
    lines: Receiver<Vec<u8>>,
    left: Vec<u8>,
}

struct Keys(Echo, Seat);

struct Slave(Echo, Seat);

type Seat = Arc<Mutex<Option<Arc<Mutex<Agent>>>>>;

static AGENTS: Mutex<BTreeMap<String, Arc<Mutex<Agent>>>> = Mutex::new(BTreeMap::new());

const MODES: [&str; 3] =
    ["⏸ manual mode on (shift+tab)", "⏵⏵ accept edits on (shift+tab)", "⏸ plan mode on (shift+tab)"];

#[derive(Clone, Default)]
pub struct Question {
    pub tabs: Vec<&'static str>,
    pub tab: usize,
    pub text: Vec<&'static str>,
    pub options: Vec<&'static str>,
    pub at: usize,
}

#[derive(Default)]
pub struct Agent {
    pub got: Vec<String>,
    pub question: Option<Question>,
    pub shows: Vec<String>,
    prompt: String,
    mode: usize,
    left: Vec<u8>,
    echo: Option<Echo>,
}

pub fn agent(program: &str) -> Arc<Mutex<Agent>> {
    AGENTS.lock().unwrap().entry(program.into()).or_default().clone()
}

impl Agent {
    pub fn ask(&mut self, question: Option<Question>) {
        self.question = question;
        self.draw();
    }

    fn take(&mut self, keys: &[u8]) {
        self.left.extend_from_slice(keys);
        while let Some(length) = self.next() {
            let key: Vec<u8> = self.left.drain(..length).collect();
            self.press(&String::from_utf8_lossy(&key));
        }
        self.draw();
    }

    fn next(&self) -> Option<usize> {
        let left = &self.left;
        if left.starts_with(b"\x1b[200~") {
            return left.windows(6).position(|part| part == b"\x1b[201~").map(|at| at + 6);
        }
        if left.starts_with(b"\x1b[") || left.starts_with(b"\x1bO") {
            return left[2..].iter().position(|byte| (0x40..0x7f).contains(byte)).map(|at| at + 3);
        }
        let first = *left.first()?;
        Some(1 + left[1..].iter().take_while(|_| first >= 0x20).take_while(|byte| **byte >= 0x20).count())
    }

    fn press(&mut self, key: &str) {
        let pasted = key.strip_prefix("\x1b[200~").and_then(|text| text.strip_suffix("\x1b[201~"));
        if let Some(question) = &mut self.question {
            let (tabs, options) = (question.tabs.len().max(1), question.options.len().max(1));
            match key {
                "\x1b[A" => question.at = (question.at + options - 1) % options,
                "\x1b[B" => question.at = (question.at + 1) % options,
                "\x1b[C" => question.tab = (question.tab + 1) % tabs,
                "\x1b[D" => question.tab = (question.tab + tabs - 1) % tabs,
                "\r" => {
                    let chosen = question.options.get(question.at).copied().unwrap_or_default();
                    self.got.push(format!("chose {chosen:?} on tab {}", question.tab));
                    self.question = None;
                }
                _ => self.got.push(format!("answered {:?}", pasted.unwrap_or(key))),
            }
            return;
        }
        match (pasted, key) {
            (Some(text), _) => self.prompt.push_str(&text.replace('\r', "\n")),
            (None, "\r") if self.prompt.trim().is_empty() => {}
            (None, "\r") => {
                let said = std::mem::take(&mut self.prompt);
                self.got.push(format!("heard {said}"));
            }
            (None, "\x15") => self.prompt.clear(),
            (None, "\x05") => {}
            (None, "\x1b[Z") => self.mode = (self.mode + 1) % MODES.len(),
            (None, text) if !text.contains(|letter: char| letter.is_control()) => self.prompt.push_str(text),
            (None, key) => self.got.push(format!("key {key:?}")),
        }
    }

    fn draw(&mut self) {
        let rule = "─".repeat(40);
        let mut lines = vec!["⏺ Ready.".to_string(), String::new()];
        match &self.question {
            Some(question) => {
                lines.push(rule);
                if !question.tabs.is_empty() {
                    let tab = |(at, label): (usize, &&str)| match at == question.tab {
                        true => format!("\x1b[7m ☐ {label} \x1b[0m"),
                        false => format!(" ☐ {label} "),
                    };
                    let tabs: String = question.tabs.iter().enumerate().map(tab).collect();
                    lines.extend([format!("← {tabs} ✔ Submit  →"), String::new()]);
                }
                lines.extend(question.text.iter().map(|line| format!(" {line}")));
                lines.push(String::new());
                lines.extend(question.options.iter().enumerate().map(|(at, option)| {
                    format!(" {} {}. {option}", if at == question.at { '❯' } else { ' ' }, at + 1)
                }));
                lines.extend([String::new(), " Enter to select · Esc to cancel".into()]);
            }
            None => {
                let mut prompt = self.prompt.lines();
                lines.extend([rule.clone(), format!("❯ {}", prompt.next().unwrap_or_default())]);
                lines.extend(prompt.map(|line| format!("  {line}")));
                lines.extend([rule, format!("  {}", MODES[self.mode])]);
            }
        }
        self.shows = lines.iter().map(|line| line.replace("\x1b[7m", "").replace("\x1b[0m", "")).collect();
        let screen = format!("\x1b[?2004h\x1b[?25l\x1b[H\x1b[J\x1b[3J{}", lines.join("\r\n"));
        if let Some(echo) = self.echo.as_ref().and_then(|echo| echo.lock().unwrap().clone()) {
            let _ = echo.send(screen.into_bytes());
        }
    }
}

#[derive(Debug)]
struct Program {
    echo: Echo,
    end: Sender<()>,
    ended: Option<Mutex<Receiver<()>>>,
}

impl PtySystem for System {
    fn openpty(&self, size: PtySize) -> anyhow::Result<PtyPair> {
        let (tell, screen) = channel();
        let echo = Arc::new(Mutex::new(Some(tell)));
        let seat = Seat::default();
        let screen = Mutex::new(Some(screen));
        let master = Master { size: Mutex::new(size), echo: echo.clone(), seat: seat.clone(), screen };
        Ok(PtyPair { slave: Box::new(Slave(echo, seat)), master: Box::new(master) })
    }
}

impl MasterPty for Master {
    fn resize(&self, size: PtySize) -> anyhow::Result<()> {
        *self.size.lock().unwrap() = size;
        if let Some(agent) = self.seat.lock().unwrap().as_ref() {
            agent.lock().unwrap().draw();
        }
        Ok(())
    }

    fn get_size(&self) -> anyhow::Result<PtySize> {
        Ok(*self.size.lock().unwrap())
    }

    fn try_clone_reader(&self) -> anyhow::Result<Box<dyn Read + Send>> {
        let lines = self.screen.lock().unwrap().take().unwrap();
        Ok(Box::new(Screen { lines, left: Vec::new() }))
    }

    fn take_writer(&self) -> anyhow::Result<Box<dyn Write + Send>> {
        Ok(Box::new(Keys(self.echo.clone(), self.seat.clone())))
    }

    #[cfg(unix)]
    fn process_group_leader(&self) -> Option<libc::pid_t> {
        None
    }

    #[cfg(unix)]
    fn as_raw_fd(&self) -> Option<std::os::fd::RawFd> {
        None
    }

    #[cfg(unix)]
    fn tty_name(&self) -> Option<std::path::PathBuf> {
        None
    }
}

impl Read for Screen {
    fn read(&mut self, into: &mut [u8]) -> Result<usize> {
        if self.left.is_empty() {
            self.left = self.lines.recv().unwrap_or_default();
        }
        let count = into.len().min(self.left.len());
        into[..count].copy_from_slice(&self.left[..count]);
        self.left.drain(..count);
        Ok(count)
    }
}

impl Write for Keys {
    fn write(&mut self, keys: &[u8]) -> Result<usize> {
        if let Some(agent) = self.1.lock().unwrap().as_ref() {
            agent.lock().unwrap().take(keys);
            return Ok(keys.len());
        }
        if let Some(echo) = self.0.lock().unwrap().as_ref() {
            let _ = echo.send(String::from_utf8_lossy(keys).replace('\r', "\r\n").into_bytes());
        }
        Ok(keys.len())
    }

    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

impl SlavePty for Slave {
    fn spawn_command(&self, command: CommandBuilder) -> anyhow::Result<Box<dyn Child + Send + Sync>> {
        let words: Vec<_> = command.get_argv().iter().map(|word| word.to_string_lossy()).collect();
        let named = |(program, _): &(&String, &Arc<Mutex<Agent>>)| words.iter().any(|word| word.contains(*program));
        let agent = AGENTS.lock().unwrap().iter().find(named).map(|(_, agent)| agent.clone());
        if let Some(agent) = agent {
            let mut started = agent.lock().unwrap();
            started.echo = Some(self.0.clone());
            started.draw();
            drop(started);
            *self.1.lock().unwrap() = Some(agent);
        }
        let (end, ended) = channel();
        Ok(Box::new(Program { echo: self.0.clone(), end, ended: Some(Mutex::new(ended)) }))
    }
}

impl ChildKiller for Program {
    fn kill(&mut self) -> Result<()> {
        self.echo.lock().unwrap().take();
        let _ = self.end.send(());
        Ok(())
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(Program { echo: self.echo.clone(), end: self.end.clone(), ended: None })
    }
}

impl Child for Program {
    fn try_wait(&mut self) -> Result<Option<ExitStatus>> {
        Ok(None)
    }

    fn wait(&mut self) -> Result<ExitStatus> {
        if let Some(ended) = &self.ended {
            let _ = ended.lock().unwrap().recv();
        }
        Ok(ExitStatus::with_exit_code(1))
    }

    fn process_id(&self) -> Option<u32> {
        None
    }

    #[cfg(windows)]
    fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
        None
    }
}
