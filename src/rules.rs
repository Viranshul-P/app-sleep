//! When may an app sleep? Nothing here talks to Windows, so every rule can be tested.

use std::time::{Duration, Instant};

/// How long an app must be out of use before it may sleep.
pub const UNUSED: Duration = Duration::from_secs(10 * 60);
/// How long it must have been quiet since the last busy sample.
pub const QUIET: Duration = Duration::from_secs(60);
/// A single interval above this rate also counts as busy.
pub const BUSY_BYTES_PER_SECOND: u64 = 60 * 1024;

/// Number of consecutive polling intervals with I/O that suggest a sustained transfer.
const SUSTAINED_INTERVALS: usize = 4;

/// Cumulative process read and write counters. These also include non-network I/O.
#[derive(Clone, Copy, Debug, Default)]
pub struct Io {
    pub read: u64,
    pub write: u64,
}

/// Tracks activity between samples from the same set of processes.
#[derive(Default)]
pub struct Activity {
    previous: Option<(Instant, Io)>,
    samples: usize,
    active: usize,
    busy: Option<Instant>,
}

impl Activity {
    /// A missing sample or a changed process set breaks the streak.
    pub fn observe(&mut self, now: Instant, counters: Option<Io>) {
        let previous = self.previous;
        self.previous = counters.map(|io| (now, io));
        let Some(((then, before), after)) = previous.zip(counters) else {
            self.samples = 0;
            self.active = 0;
            return;
        };
        let Some((read, write)) = after.read.checked_sub(before.read).zip(after.write.checked_sub(before.write)) else {
            self.samples = 0;
            self.active = 0;
            return;
        };
        let elapsed = now.saturating_duration_since(then).as_secs_f64();
        if elapsed == 0.0 {
            self.samples = 0;
            self.active = 0;
            return;
        }
        let bytes = read.saturating_add(write);
        self.samples = (self.samples + 1).min(SUSTAINED_INTERVALS);
        self.active = if bytes > 0 { (self.active + 1).min(SUSTAINED_INTERVALS) } else { 0 };
        if bytes as f64 / elapsed > BUSY_BYTES_PER_SECOND as f64 || self.active >= SUSTAINED_INTERVALS {
            self.busy = Some(now);
        }
    }

    /// Start a new baseline when the monitored process changes.
    pub fn reset_samples(&mut self) {
        self.previous = None;
        self.samples = 0;
        self.active = 0;
    }

    pub fn quiet(&self, now: Instant) -> Duration {
        // Protect a new transfer while we collect enough samples to recognize it.
        if self.samples < SUSTAINED_INTERVALS || (self.active > 0 && self.active < SUSTAINED_INTERVALS) {
            return Duration::ZERO;
        }
        self.busy.map_or(Duration::MAX, |t| now.saturating_duration_since(t))
    }
}

/// What we know about one open app.
#[derive(Debug, Clone)]
pub struct Facts {
    /// Its file says that it may sleep.
    pub allowed: bool,
    /// It has a window that is open or minimized, so there is something to click.
    pub has_window: bool,
    /// Some of a window can be seen on a screen right now, or it is in front.
    pub in_view: bool,
    /// It plays sound or uses the microphone.
    pub sound: bool,
    /// It started a program that is not part of it, such as a build in a terminal.
    pub runs_others: bool,
    /// Processes that could sleep.
    pub helpers: usize,
    pub unused: Duration,
    pub quiet: Duration,
}

impl Facts {
    /// Why it must stay awake whatever happens to memory.
    pub fn must_stay_awake(&self) -> Option<&'static str> {
        [
            (!self.allowed, "always awake"),
            (!self.has_window, "awake, no window to wake it with"),
            (self.in_view, "awake, on screen"),
            (self.sound, "awake, using sound or the microphone"),
            (self.runs_others, "awake, running another program"),
            (self.quiet < QUIET, "awake, checking or using I/O"),
            (self.helpers == 0, "awake, nothing in it can sleep"),
        ]
        .into_iter()
        .find_map(|(yes, why)| yes.then_some(why))
    }
}

/// Less than a fifth of the memory is free.
pub fn memory_is_short(free: u64, total: u64) -> bool {
    free < total / 5
}

/// The app to put to sleep next: the one unused for longest. One at a time, so no more sleep than needed.
pub fn next_to_sleep<K: Copy>(apps: &[(K, Facts)], unused: Duration) -> Option<K> {
    apps.iter()
        .filter(|(_, f)| f.unused >= unused && f.must_stay_awake().is_none())
        .max_by_key(|(_, f)| f.unused)
        .map(|(k, _)| *k)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn io(read: u64, write: u64) -> Option<Io> {
        Some(Io { read, write })
    }

    #[test]
    fn a_slow_transfer_is_protected_until_it_goes_quiet() {
        let start = Instant::now();
        let mut activity = Activity::default();
        activity.observe(start, io(0, 0));
        for i in 1..=6 {
            let now = start + Duration::from_secs(i * 5);
            activity.observe(now, io(0, i * 50 * 1024));
            assert!(activity.quiet(now) < QUIET);
        }
        let stopped = start + Duration::from_secs(35);
        activity.observe(stopped, io(0, 6 * 50 * 1024));
        assert!(activity.quiet(stopped + QUIET) >= QUIET);
    }

    #[test]
    fn short_background_bursts_do_not_refresh_busy() {
        let start = Instant::now();
        let mut activity = Activity::default();
        for (i, bytes) in [0, 100, 200, 300, 300, 400, 400].into_iter().enumerate() {
            let now = start + Duration::from_secs(i as u64 * 5);
            activity.observe(now, io(bytes, 0));
        }
        assert_eq!(activity.quiet(start + Duration::from_secs(30)), Duration::MAX);
    }

    #[test]
    fn missing_reset_or_changed_counters_break_the_streak() {
        let start = Instant::now();
        let mut activity = Activity::default();
        activity.observe(start, io(0, 0));
        activity.observe(start + Duration::from_secs(5), io(100, 100));
        activity.observe(start + Duration::from_secs(10), io(200, 200));
        activity.observe(start + Duration::from_secs(15), io(1, 1));
        activity.observe(start + Duration::from_secs(20), io(2, 2));
        activity.observe(start + Duration::from_secs(25), None);
        activity.observe(start + Duration::from_secs(30), io(500, 500));
        activity.reset_samples();
        activity.observe(start + Duration::from_secs(35), io(1000, 1000));
        assert_eq!(activity.quiet(start + Duration::from_secs(35)), Duration::ZERO);
    }

    #[test]
    fn fast_transfers_still_count_immediately() {
        let start = Instant::now();
        let mut activity = Activity::default();
        activity.observe(start, io(0, 0));
        let now = start + Duration::from_secs(5);
        activity.observe(now, io(400 * 1024, 0));
        activity.observe(now + Duration::from_secs(5), io(400 * 1024, 0));
        assert!(activity.quiet(now + Duration::from_secs(5)) < QUIET);
    }

    fn idle(minutes: u64) -> Facts {
        let t = Duration::from_secs(minutes * 60);
        Facts {
            allowed: true,
            has_window: true,
            in_view: false,
            sound: false,
            runs_others: false,
            helpers: 5,
            unused: t,
            quiet: t,
        }
    }

    #[test]
    fn the_longest_unused_app_sleeps_first() {
        assert_eq!(next_to_sleep(&[(1, idle(11)), (2, idle(30)), (3, idle(12))], UNUSED), Some(2));
        assert_eq!(next_to_sleep(&[(1, idle(9))], UNUSED), None);
    }

    #[test]
    fn each_rule_alone_keeps_an_app_awake() {
        assert_eq!(idle(60).must_stay_awake(), None);
        let rules: [fn(&mut Facts); 7] = [
            |f| f.allowed = false,
            |f| f.has_window = false,
            |f| f.in_view = true,
            |f| f.sound = true,
            |f| f.runs_others = true,
            |f| f.quiet = Duration::from_secs(5),
            |f| f.helpers = 0,
        ];
        for (i, broken) in rules.iter().enumerate() {
            let mut f = idle(60);
            broken(&mut f);
            assert_eq!(next_to_sleep(&[(1, f)], UNUSED), None, "rule {i}");
        }
    }

    #[test]
    fn memory_is_short_below_a_fifth() {
        assert!(memory_is_short(1500, 8000));
        assert!(!memory_is_short(1600, 8000));
    }
}
