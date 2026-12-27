//! Live progress, measured rather than guessed.

use crate::error::{Fail, Result};
use crate::model::{MIB, Side};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// Reading both sides and working out what is left.
    #[default]
    Looking,
    Copying,
    /// Matching SHA-256 on both devices.
    Checking,
    /// Deleting originals whose copies matched.
    Releasing,
    Finishing,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// Seconds since this run started.
    pub at: f64,
    /// Bytes per second; zero while nothing is being copied.
    pub speed: f64,
    pub from: Option<Side>,
}

/// How far one folder has got.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Crossing {
    pub name: String,
    pub to: Option<Side>,
    pub total: u64,
    pub crossed: u64,
}

#[derive(Debug)]
struct Inner {
    crossings: Vec<Crossing>,
    item: usize,
    started: Instant,
    phase: Phase,
    phase_since: Instant,
    total: u64,
    /// Bytes whose originals have been released, including before a resume.
    settled: u64,
    settled_before: u64,
    files_total: usize,
    files_settled: usize,
    /// Bytes of the current step that have crossed, and that have been checked.
    step_copied: u64,
    step_checked: u64,
    step_total: u64,
    folder: String,
    file: String,
    from: Option<Side>,
    /// Totals for averages. Time only counts while that activity is running.
    copied: u64,
    copy_time: Duration,
    checked: u64,
    check_time: Duration,
    window: VecDeque<(Instant, u64)>,
    samples: Vec<Sample>,
    expected: Option<f64>,
}

/// What the window draws. A plain copy, so drawing never blocks the transfer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub crossings: Vec<Crossing>,
    pub phase: Phase,
    pub folder: String,
    pub file: String,
    pub from: Option<Side>,
    pub total: u64,
    /// Settled bytes plus what has crossed in the current step.
    pub done: u64,
    pub settled: u64,
    pub files_total: usize,
    pub files_settled: usize,
    pub step_copied: u64,
    pub step_checked: u64,
    pub step_total: u64,
    /// Right now, over the last two seconds. `None` unless copying.
    pub current: Option<f64>,
    pub average: Option<f64>,
    pub fastest: Option<f64>,
    /// The estimate this run started with.
    pub expected: Option<f64>,
    pub seconds_left: Option<f64>,
    pub elapsed: f64,
    pub samples: Vec<Sample>,
}

#[derive(Debug)]
pub struct Meter {
    inner: Mutex<Inner>,
    pause: AtomicBool,
}

const WINDOW: Duration = Duration::from_secs(2);
const SAMPLE_EVERY: f64 = 0.5;
const MAX_SAMPLES: usize = 1200;

impl Meter {
    pub fn new(expected: Option<f64>) -> Self {
        let now = Instant::now();
        Self {
            inner: Mutex::new(Inner {
                crossings: Vec::new(),
                item: 0,
                started: now,
                phase: Phase::Looking,
                phase_since: now,
                total: 0,
                settled: 0,
                settled_before: 0,
                files_total: 0,
                files_settled: 0,
                step_copied: 0,
                step_checked: 0,
                step_total: 0,
                folder: String::new(),
                file: String::new(),
                from: None,
                copied: 0,
                copy_time: Duration::ZERO,
                checked: 0,
                check_time: Duration::ZERO,
                window: VecDeque::new(),
                samples: Vec::new(),
                expected,
            }),
            pause: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn pause(&self) {
        self.pause.store(true, Ordering::Relaxed);
    }
    pub fn pausing(&self) -> bool {
        self.pause.load(Ordering::Relaxed)
    }
    /// Every long loop passes through here, so Pause takes effect within one block.
    pub fn checkpoint(&self) -> Result<()> {
        if self.pausing() { Err(Fail::Paused) } else { Ok(()) }
    }

    pub fn totals(&self, bytes: u64, settled: u64, files: usize, files_settled: usize) {
        let mut m = self.lock();
        (m.total, m.settled, m.settled_before, m.files_total, m.files_settled) = (bytes, settled, settled, files, files_settled);
    }
    pub fn enter(&self, phase: Phase) {
        self.lock().enter(phase, Instant::now());
    }
    pub fn crossings(&self, crossings: Vec<Crossing>) {
        self.lock().crossings = crossings;
    }
    pub fn step(&self, item: usize, folder: &str, from: Side, bytes: u64) {
        let mut m = self.lock();
        m.item = item;
        m.folder = folder.into();
        m.from = Some(from);
        (m.step_copied, m.step_checked, m.step_total) = (0, 0, bytes);
    }
    pub fn file(&self, name: &str) {
        self.lock().file = name.into();
    }
    /// Bytes that were already on the other side before this run touched the step.
    pub fn already(&self, bytes: u64) {
        self.lock().step_copied += bytes;
    }
    /// Takes back bytes from a copy that has to be made again.
    pub fn again(&self, bytes: u64) {
        let mut m = self.lock();
        m.step_copied = m.step_copied.saturating_sub(bytes);
        m.step_checked = 0;
    }
    pub fn copied(&self, bytes: u64) -> Result<()> {
        self.lock().copy(bytes, Instant::now());
        self.checkpoint()
    }
    pub fn checked(&self, bytes: u64) -> Result<()> {
        let mut m = self.lock();
        m.step_checked += bytes;
        m.checked += bytes;
        drop(m);
        self.checkpoint()
    }
    pub fn settle(&self, bytes: u64, files: usize) {
        let mut m = self.lock();
        m.settled += bytes;
        let item = m.item;
        if let Some(c) = m.crossings.get_mut(item) {
            c.crossed += bytes;
        }
        m.files_settled += files;
        (m.step_copied, m.step_checked, m.step_total) = (0, 0, 0);
    }
    /// Average copy speed and check speed for this run, for next time's estimate.
    pub fn learned(&self) -> (Option<f64>, Option<f64>) {
        let m = self.lock();
        let (copy, check) = m.times(Instant::now());
        (rate(m.copied, copy), rate(m.checked, check))
    }
    pub fn view(&self) -> View {
        self.lock().view(Instant::now())
    }
}

fn rate(bytes: u64, time: Duration) -> Option<f64> {
    (bytes > 0 && time.as_secs_f64() > 0.2).then_some(bytes as f64 / time.as_secs_f64())
}

impl Inner {
    fn enter(&mut self, phase: Phase, now: Instant) {
        let (copy, check) = self.times(now);
        (self.copy_time, self.check_time) = (copy, check);
        self.phase = phase;
        self.phase_since = now;
        self.window.clear();
        self.window.push_back((now, self.copied));
    }
    fn times(&self, now: Instant) -> (Duration, Duration) {
        let running = now.saturating_duration_since(self.phase_since);
        let on = |phase| if self.phase == phase { running } else { Duration::ZERO };
        (self.copy_time + on(Phase::Copying), self.check_time + on(Phase::Checking))
    }
    fn copy(&mut self, bytes: u64, now: Instant) {
        self.copied += bytes;
        self.step_copied += bytes;
        self.window.push_back((now, self.copied));
        while self.window.len() > 2 && now.duration_since(self.window[1].0) > WINDOW {
            self.window.pop_front();
        }
    }
    fn current(&self, now: Instant) -> Option<f64> {
        if self.phase != Phase::Copying {
            return None;
        }
        let (since, bytes) = *self.window.front()?;
        let seconds = now.duration_since(since).as_secs_f64();
        (seconds > 0.15).then(|| (self.copied - bytes) as f64 / seconds)
    }
    fn view(&mut self, now: Instant) -> View {
        let elapsed = now.duration_since(self.started).as_secs_f64();
        let current = self.current(now);
        if self.samples.last().is_none_or(|s| elapsed - s.at >= SAMPLE_EVERY) && self.phase != Phase::Looking {
            self.samples.push(Sample { at: elapsed, speed: current.unwrap_or(0.0), from: self.from });
            if self.samples.len() > MAX_SAMPLES {
                // Keep the whole story at half the detail.
                self.samples = self.samples.chunks(2).map(|c| c[0]).collect();
            }
        }
        let (copy, check) = self.times(now);
        let average = rate(self.copied, copy);
        let left = self.total.saturating_sub(self.settled);
        let to_copy = left.saturating_sub(self.step_copied);
        let to_check = left.saturating_sub(self.step_checked);
        // Lean on the starting estimate until this run has shown its own pace.
        let pace = match (average, self.expected) {
            (Some(a), Some(e)) => {
                let trust = (self.copied as f64 / (512 * MIB) as f64).max(copy.as_secs_f64() / 8.0).min(1.0);
                Some(1.0 / (trust / a + (1.0 - trust) / e))
            }
            (a, e) => a.filter(|_| self.copied > 32 * MIB).or(e),
        };
        let checking = rate(self.checked, check);
        let seconds_left = pace.map(|p| to_copy as f64 / p + checking.map_or(0.0, |c| to_check as f64 / c));
        let mut crossings = self.crossings.clone();
        if let Some(c) = crossings.get_mut(self.item) {
            c.crossed = (c.crossed + self.step_copied).min(c.total);
        }
        View {
            crossings,
            phase: self.phase,
            folder: self.folder.clone(),
            file: self.file.clone(),
            from: self.from,
            total: self.total,
            done: (self.settled + self.step_copied).min(self.total),
            settled: self.settled,
            files_total: self.files_total,
            files_settled: self.files_settled,
            step_copied: self.step_copied,
            step_checked: self.step_checked,
            step_total: self.step_total,
            current,
            average,
            fastest: self.samples.iter().map(|s| s.speed).reduce(f64::max).filter(|s| *s > 0.0),
            expected: self.expected,
            seconds_left,
            elapsed,
            samples: self.samples.clone(),
        }
    }
}

/// Speeds seen before, per phone and direction.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Speeds {
    #[serde(default)]
    phones: BTreeMap<String, Seen>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    pub to_phone: Option<f64>,
    pub to_pc: Option<f64>,
    pub check: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Basis {
    /// Seen on this phone with this PC.
    Measured,
    /// Read off the USB link. Good enough to tell minutes from hours.
    Link(u32),
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Estimate {
    /// Bytes per second over the whole swap.
    pub speed: f64,
    pub seconds: f64,
    pub basis: Basis,
}

impl Speeds {
    pub fn seen(&self, serial: &str) -> Seen {
        self.phones.get(serial).copied().unwrap_or_default()
    }
    pub fn learn(&mut self, serial: &str, from: Side, copy: Option<f64>, check: Option<f64>) {
        let seen = self.phones.entry(serial.into()).or_default();
        let slot = if from == Side::Pc { &mut seen.to_phone } else { &mut seen.to_pc };
        *slot = copy.or(*slot);
        seen.check = check.or(seen.check);
    }
    /// How long these bytes should take, or `None` when there is nothing honest to go on.
    pub fn estimate(&self, serial: &str, link: Option<u32>, to_phone: u64, to_pc: u64) -> Option<Estimate> {
        let seen = self.seen(serial);
        let bytes = to_phone + to_pc;
        if bytes == 0 {
            return None;
        }
        let guess = link.map(link_speed);
        let pick = |bytes: u64, own: Option<f64>, twin: Option<f64>| match own.or(twin).or(guess) {
            _ if bytes == 0 => Some(0.0),
            speed => speed.map(|s| bytes as f64 / s),
        };
        let copy = pick(to_phone, seen.to_phone, seen.to_pc)? + pick(to_pc, seen.to_pc, seen.to_phone)?;
        let measured = seen.to_phone.or(seen.to_pc).is_some();
        Some(Estimate {
            speed: bytes as f64 / copy,
            seconds: copy + bytes as f64 / seen.check.unwrap_or(CHECK_GUESS),
            basis: if measured { Basis::Measured } else { Basis::Link(link.unwrap_or(0)) },
        })
    }
}

/// Reading and matching both copies, until this phone has shown its own pace.
const CHECK_GUESS: f64 = (400 * MIB) as f64;

/// A deliberately cautious rule of thumb, used only until a real speed is known.
fn link_speed(mbps: u32) -> f64 {
    let mb = if mbps >= 5000 { 200.0 } else { f64::from(mbps) / 8.0 * 0.55 };
    mb * MIB as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, seconds: f64) -> Instant {
        start + Duration::from_secs_f64(seconds)
    }

    #[test]
    fn a_slow_cable_soon_outweighs_a_hopeful_estimate() {
        let meter = Meter::new(Some((200 * MIB) as f64));
        meter.totals(1000 * MIB, 0, 1, 0);
        let mut m = meter.lock();
        let t = Instant::now();
        m.started = t;
        m.enter(Phase::Copying, t);
        for i in 1..=40 {
            m.copy(MIB, at(t, f64::from(i) * 0.1)); // 10 MB/s for 4 s: half way to trusting it
        }
        let left = m.view(at(t, 4.0)).seconds_left.unwrap();
        assert!((45.0..60.0).contains(&left), "{left}");
    }

    #[test]
    fn current_speed_follows_the_last_two_seconds_and_average_remembers() {
        let meter = Meter::new(None);
        meter.totals(1000 * MIB, 0, 1, 0);
        let mut m = meter.lock();
        let t = Instant::now();
        m.started = t;
        m.enter(Phase::Copying, t);
        for i in 1..=40 {
            m.copy(20 * MIB, at(t, f64::from(i) * 0.1)); // 200 MB/s for 4 s
        }
        for i in 1..=30 {
            m.copy(5 * MIB, at(t, 4.0 + f64::from(i) * 0.1)); // 50 MB/s for 3 s
        }
        let v = m.view(at(t, 7.0));
        let mb = |s: Option<f64>| s.unwrap() / MIB as f64;
        assert!((mb(v.current) - 50.0).abs() < 4.0, "{}", mb(v.current));
        assert!((mb(v.average) - 950.0 / 7.0).abs() < 2.0);
        assert!(v.seconds_left.unwrap() < 1.0);
    }

    #[test]
    fn a_stalled_cable_reads_as_slowing_down() {
        let meter = Meter::new(None);
        let mut m = meter.lock();
        let t = Instant::now();
        m.enter(Phase::Copying, t);
        for i in 1..=20 {
            m.copy(20 * MIB, at(t, f64::from(i) * 0.1));
        }
        let before = m.current(at(t, 2.0)).unwrap();
        let after = m.current(at(t, 12.0)).unwrap();
        assert!(after < before / 4.0);
    }

    #[test]
    fn checking_time_does_not_drag_the_copy_average_down() {
        let meter = Meter::new(None);
        let mut m = meter.lock();
        let t = Instant::now();
        m.enter(Phase::Copying, t);
        m.copy(100 * MIB, at(t, 1.0));
        m.enter(Phase::Checking, at(t, 1.0));
        m.checked += 100 * MIB;
        let v = m.view(at(t, 3.0));
        assert_eq!(v.current, None);
        assert!((v.average.unwrap() / MIB as f64 - 100.0).abs() < 0.1);
    }

    #[test]
    fn estimates_say_what_they_are_based_on() {
        let mut speeds = Speeds::default();
        assert_eq!(speeds.estimate("a", None, 5, 5), None);
        assert_eq!(speeds.estimate("a", Some(5000), 5, 5).unwrap().basis, Basis::Link(5000));
        speeds.learn("a", Side::Pc, Some(100.0), Some(1000.0));
        let e = speeds.estimate("a", Some(5000), 1000, 0).unwrap();
        // Ten seconds to copy and one to check.
        assert_eq!((e.basis, e.speed, e.seconds), (Basis::Measured, 100.0, 11.0));
    }

    #[test]
    fn the_graph_stays_small_on_long_swaps() {
        let meter = Meter::new(None);
        let mut m = meter.lock();
        let t = Instant::now();
        m.started = t;
        m.enter(Phase::Copying, t);
        for i in 0..5000 {
            m.view(at(t, f64::from(i)));
        }
        assert!(m.samples.len() <= MAX_SAMPLES);
        assert!(m.samples[0].at < 8.0);
    }
}
