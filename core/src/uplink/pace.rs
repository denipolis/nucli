use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub const WAY: usize = 131072;
pub const PART: usize = 32768;
pub const SCREEN: usize = 49152;
const FIRST: usize = 1048576;
const MOST: usize = 8388608;
const SPELL: Duration = Duration::from_millis(250);

pub struct Stream {
    pub tab: String,
    ended: AtomicBool,
    behind: AtomicBool,
    pub(super) waiting: AtomicUsize,
    passed: AtomicUsize,
}

impl Stream {
    pub fn new(tab: &str) -> Stream {
        Stream {
            tab: tab.to_string(),
            ended: AtomicBool::new(false),
            behind: AtomicBool::new(false),
            waiting: AtomicUsize::new(0),
            passed: AtomicUsize::new(0),
        }
    }

    pub fn end(&self) {
        self.ended.store(true, Ordering::Release);
    }

    pub fn is_live(&self) -> bool {
        !self.ended.load(Ordering::Acquire)
    }

    pub fn is_behind(&self) -> bool {
        self.behind.load(Ordering::Acquire)
    }

    pub(super) fn fall_behind(&self) {
        self.behind.store(true, Ordering::Release);
    }

    pub(super) fn count(&self, bytes: usize) {
        self.waiting.fetch_add(bytes, Ordering::AcqRel);
        self.passed.fetch_add(bytes, Ordering::AcqRel);
    }

    pub fn calms_down(&self) -> bool {
        self.passed.swap(0, Ordering::AcqRel) <= PART && self.waiting.load(Ordering::Acquire) == 0
    }
}

pub struct Line(AtomicUsize);

impl Default for Line {
    fn default() -> Line {
        Line(AtomicUsize::new(FIRST))
    }
}

impl Line {
    pub fn copy(&self) -> usize {
        self.0.load(Ordering::Acquire).clamp(2 * WAY, MOST)
    }

    pub fn patience(&self) -> usize {
        (self.0.load(Ordering::Acquire) / 2).clamp(WAY, MOST)
    }
}

#[derive(Default)]
pub struct Pace {
    way: usize,
    read: usize,
    since: Option<Instant>,
}

impl Pace {
    pub fn is_full(&self) -> bool {
        self.way >= WAY
    }

    pub fn sent(&mut self, bytes: usize, now: Instant) {
        self.way += bytes;
        if self.way >= WAY / 4 && self.since.is_none() {
            (self.since, self.read) = (Some(now), 0);
        }
    }

    pub fn read(&mut self, bytes: usize, now: Instant, line: &Line) {
        let bytes = bytes.min(self.way);
        self.way -= bytes;
        self.read += bytes;
        let Some(since) = self.since else { return };
        let took = now.saturating_duration_since(since);
        let speed = (self.read as f64 / took.as_secs_f64().max(0.0001)) as usize;
        if self.way < WAY / 4 {
            line.0.fetch_max(speed, Ordering::AcqRel);
            self.since = None;
        } else if took >= SPELL {
            line.0.store(speed, Ordering::Release);
            (self.since, self.read) = (Some(now), 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flood(speed: usize, line: &Line) {
        let (mut pace, mut now) = (Pace::default(), Instant::now());
        for _ in 0..(2 * speed / PART).max(20) {
            while !pace.is_full() {
                pace.sent(PART, now);
            }
            now += Duration::from_secs_f64(PART as f64 / speed as f64);
            pace.read(PART, now, line);
        }
    }

    #[test]
    fn a_slow_line_gets_little_at_a_time_and_a_fast_one_everything() {
        let line = Line::default();
        assert_eq!((line.copy(), line.patience()), (FIRST, FIRST / 2));
        flood(500000, &line);
        assert!((450000..=550000).contains(&line.copy()), "{}", line.copy());
        assert!((225000..=275000).contains(&line.patience()));
        flood(60000, &line);
        assert_eq!((line.copy(), line.patience()), (2 * WAY, WAY));
        flood(100000000, &line);
        assert_eq!((line.copy(), line.patience()), (MOST, MOST));
    }

    #[test]
    fn a_wrong_receipt_never_counts_more_than_was_sent() {
        let (mut pace, now, line) = (Pace::default(), Instant::now(), Line::default());
        pace.read(usize::MAX, now, &line);
        pace.sent(WAY, now);
        assert!(pace.is_full());
        pace.read(usize::MAX, now + Duration::from_secs(1), &line);
        assert!(!pace.is_full() && pace.way == 0);
    }
}
