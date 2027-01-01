//! Countdown and stopwatch.
use std::time::{Duration, Instant};

const MINUTE: Duration = Duration::from_secs(60);
const LONGEST: u32 = 24 * 60;

/// Time that only passes while it runs.
#[derive(Clone, Copy, Default)]
struct Run {
    before: Duration,
    since: Option<Instant>,
}

impl Run {
    fn elapsed(&self, now: Instant) -> Duration {
        self.before + self.since.map_or(Duration::ZERO, |s| now.saturating_duration_since(s))
    }

    fn toggle(&mut self, now: Instant) {
        *self = Self { before: self.elapsed(now), since: if self.since.is_some() { None } else { Some(now) } };
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Action {
    Stopwatch(bool),
    /// Lengths in minutes
    Add(i32),
    Set(u32),
    Toggle,
    Reset,
}

pub struct Timer {
    /// Which of the two the card shows
    pub stopwatch: bool,
    pub minutes: u32,
    countdown: Run,
    watch: Run,
}

impl Default for Timer {
    fn default() -> Self {
        Self { stopwatch: false, minutes: 5, countdown: Run::default(), watch: Run::default() }
    }
}

impl Timer {
    pub fn act(&mut self, action: Action, now: Instant) {
        let run = if self.stopwatch { &mut self.watch } else { &mut self.countdown };
        match action {
            Action::Stopwatch(on) => self.stopwatch = on,
            Action::Add(minutes) => self.minutes = self.minutes.saturating_add_signed(minutes).clamp(1, LONGEST),
            Action::Set(minutes) => self.minutes = minutes.clamp(1, LONGEST),
            Action::Toggle => run.toggle(now),
            Action::Reset => *run = Run::default(),
        }
    }

    fn length(&self) -> Duration {
        MINUTE * self.minutes
    }

    fn left(&self, now: Instant) -> Duration {
        self.length().saturating_sub(self.countdown.elapsed(now))
    }

    /// Whether what the card shows is counting now.
    pub fn running(&self) -> bool {
        if self.stopwatch { self.watch.since.is_some() } else { self.countdown.since.is_some() }
    }

    /// Whether what the card shows was started and not reset.
    pub fn started(&self, now: Instant) -> bool {
        !if self.stopwatch { self.watch } else { self.countdown }.elapsed(now).is_zero() || self.running()
    }

    /// How much of the countdown has passed, 0 to 1.
    pub fn progress(&self, now: Instant) -> f32 {
        1.0 - self.left(now).as_secs_f32() / self.length().as_secs_f32()
    }

    /// Returns true once when the countdown ends, and sets it back to its full length.
    pub fn finished(&mut self, now: Instant) -> bool {
        let done = self.countdown.since.is_some() && self.left(now).is_zero();
        if done {
            self.countdown = Run::default();
        }
        done
    }

    /// The card's large time.
    pub fn text(&self, now: Instant) -> String {
        if !self.stopwatch {
            return clock(seconds_left(self.left(now)));
        }
        let t = self.watch.elapsed(now);
        format!("{}.{}", clock(t.as_secs()), t.subsec_millis() / 100)
    }

    /// For the resting pill: the countdown, or else the stopwatch, while it runs.
    pub fn pill(&self, now: Instant) -> Option<String> {
        if self.countdown.since.is_some() {
            return Some(clock(seconds_left(self.left(now))));
        }
        self.watch.since.map(|_| clock(self.watch.elapsed(now).as_secs()))
    }
}

/// Rounded up, so a countdown starts at its full length and ends the moment it shows 0:00.
fn seconds_left(left: Duration) -> u64 {
    left.as_millis().div_ceil(1000) as u64
}

fn clock(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countdown_pauses_and_finishes_once() {
        let (mut t, start) = (Timer::default(), Instant::now());
        let at = |seconds: f32| start + Duration::from_secs_f32(seconds);
        t.act(Action::Set(1), at(0.0));
        t.act(Action::Add(1), at(0.0));
        assert_eq!((t.text(at(0.0)).as_str(), t.pill(at(0.0)), t.started(at(0.0))), ("2:00", None, false));
        t.act(Action::Toggle, at(0.0));
        assert_eq!(t.pill(at(30.5)).unwrap(), "1:30");
        assert_eq!(t.progress(at(60.0)), 0.5);
        t.act(Action::Toggle, at(60.0)); // pause for a long while
        assert_eq!((t.text(at(900.0)).as_str(), t.pill(at(900.0)), t.finished(at(900.0))), ("1:00", None, false));
        assert!(t.started(at(900.0)) && !t.running());
        t.act(Action::Toggle, at(1000.0));
        assert!(!t.finished(at(1059.9)));
        assert!(t.finished(at(1060.1)));
        assert!(!t.finished(at(1060.2)));
        assert_eq!(t.text(at(1061.0)), "2:00");
        t.act(Action::Add(-9), at(1061.0));
        assert_eq!(t.minutes, 1);
        t.act(Action::Set(90), at(1061.0));
        assert_eq!(t.text(at(1061.0)), "1:30:00");
    }

    #[test]
    fn stopwatch_runs_beside_the_countdown() {
        let (mut t, start) = (Timer::default(), Instant::now());
        let at = |seconds: f32| start + Duration::from_secs_f32(seconds);
        t.act(Action::Stopwatch(true), at(0.0));
        t.act(Action::Toggle, at(0.0));
        assert_eq!(t.text(at(65.25)), "1:05.2");
        assert_eq!(t.pill(at(65.25)).unwrap(), "1:05");
        t.act(Action::Stopwatch(false), at(70.0));
        t.act(Action::Toggle, at(70.0));
        assert_eq!(t.pill(at(71.0)).unwrap(), "4:59", "the countdown matters more");
        t.act(Action::Stopwatch(true), at(80.0));
        t.act(Action::Reset, at(80.0));
        assert_eq!(t.text(at(99.0)), "0:00.0");
        assert!(t.pill(at(99.0)).is_some(), "the countdown goes on");
    }
}
