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
    screen: Mutex<Option<Receiver<Vec<u8>>>>,
}

struct Screen {
    lines: Receiver<Vec<u8>>,
    left: Vec<u8>,
}

struct Keys(Echo);

struct Slave(Echo);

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
        let master = Master { size: Mutex::new(size), echo: echo.clone(), screen: Mutex::new(Some(screen)) };
        Ok(PtyPair { slave: Box::new(Slave(echo)), master: Box::new(master) })
    }
}

impl MasterPty for Master {
    fn resize(&self, size: PtySize) -> anyhow::Result<()> {
        *self.size.lock().unwrap() = size;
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
        Ok(Box::new(Keys(self.echo.clone())))
    }

    fn process_group_leader(&self) -> Option<libc::pid_t> {
        None
    }

    fn as_raw_fd(&self) -> Option<std::os::fd::RawFd> {
        None
    }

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
    fn spawn_command(&self, _: CommandBuilder) -> anyhow::Result<Box<dyn Child + Send + Sync>> {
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
}
