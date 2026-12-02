//! Bringing the gateway back on its own (D85).
//!
//! While remote access is on and a device is paired, every Telchar session
//! that holds sessions for the phones (the TUI, `telchar serve`, ACP)
//! keeps an eye on the gateway. Its owner connection to the gateway is the
//! cheap signal: when that ends, it checks at once. Otherwise it checks
//! every [`CHECK`], and at once after the machine slept (the wall clock
//! moved [`SLEPT`] further than the monotonic one, which stops while it
//! sleeps). A gateway that's gone is started again with
//! [`super::control::ensure`], whose start lock lets one session start it
//! while the others wait and find it running. A start that fails backs
//! off, from [`BACKOFF_MIN`] doubling to [`BACKOFF_MAX`], so a gateway that
//! can't start isn't retried in a storm.
//!
//! [`Watchdog`] is the timing alone, with the clocks passed in, so tests
//! can drive it with fake ones.

use std::time::{Duration, Instant, SystemTime};

/// How often a session checks the gateway when nothing says it's gone.
pub const CHECK: Duration = Duration::from_secs(30);
/// How far the wall clock must run ahead of the monotonic one between two
/// looks for it to count as a sleep.
pub const SLEPT: Duration = Duration::from_secs(60);
/// The wait after a failed start, doubling with each failure in a row.
pub const BACKOFF_MIN: Duration = Duration::from_secs(15);
/// The longest wait between starts that fail.
pub const BACKOFF_MAX: Duration = Duration::from_secs(600);

/// When to check that the gateway runs.
#[derive(Debug, Default)]
pub struct Watchdog {
    /// The next regular check; `None` checks at the next look.
    next: Option<Instant>,
    /// The clocks at the last look, to see a sleep.
    last: Option<(Instant, SystemTime)>,
    /// Starts that failed in a row.
    failures: u32,
    /// No start before this, after a failure.
    retry_at: Option<Instant>,
}

impl Watchdog {
    pub fn new() -> Watchdog {
        Watchdog::default()
    }

    /// Whether to check now, given the monotonic and wall clocks. A sleep
    /// since the last look checks at once, even during a backoff: waking
    /// up is worth one try.
    pub fn due(&mut self, now: Instant, wall: SystemTime) -> bool {
        let slept = self.last.is_some_and(|(m, w)| {
            let mono = now.saturating_duration_since(m);
            let real = wall.duration_since(w).unwrap_or_default();
            real > mono + SLEPT
        });
        self.last = Some((now, wall));
        if slept {
            return true;
        }
        if self.retry_at.is_some_and(|r| now < r) {
            return false;
        }
        self.next.is_none_or(|n| now >= n)
    }

    /// The connection to the gateway ended: check at the next look.
    pub fn lost(&mut self) {
        self.next = None;
    }

    /// A check was made: the next regular one is [`CHECK`] away.
    pub fn checked(&mut self, now: Instant) {
        self.next = Some(now + CHECK);
    }

    /// A start failed: wait longer before the next one. The wait.
    pub fn failed(&mut self, now: Instant) -> Duration {
        self.failures = self.failures.saturating_add(1);
        let wait = BACKOFF_MIN
            .saturating_mul(1u32 << (self.failures - 1).min(16))
            .min(BACKOFF_MAX);
        self.retry_at = Some(now + wait);
        wait
    }

    /// Starts that failed in a row.
    pub fn failures(&self) -> u32 {
        self.failures
    }

    /// The gateway runs (it was started, or found running): no backoff.
    pub fn running(&mut self) {
        self.failures = 0;
        self.retry_at = None;
    }
}

/// Whether a session should start the gateway: remote access is on, a
/// device is paired, nobody stopped it on purpose (`telchar remote stop`),
/// it isn't running, and this is the `telchar` program (never a test
/// binary or another embedder).
pub fn should_start(
    enabled: bool,
    devices: usize,
    stopped: bool,
    running: bool,
    can_launch: bool,
) -> bool {
    enabled && devices > 0 && !stopped && !running && can_launch
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clocks() -> (Instant, SystemTime) {
        (Instant::now(), SystemTime::now())
    }

    #[test]
    fn the_first_look_checks_then_every_check_interval() {
        let (t, w) = clocks();
        let mut d = Watchdog::new();
        assert!(d.due(t, w));
        d.checked(t);
        assert!(!d.due(t + Duration::from_secs(2), w + Duration::from_secs(2)));
        assert!(!d.due(t + CHECK - Duration::from_secs(1), w + CHECK));
        assert!(d.due(t + CHECK, w + CHECK + Duration::from_secs(1)));
    }

    #[test]
    fn a_lost_connection_checks_at_once() {
        let (t, w) = clocks();
        let mut d = Watchdog::new();
        d.checked(t);
        assert!(!d.due(t + Duration::from_secs(1), w + Duration::from_secs(1)));
        d.lost();
        assert!(d.due(t + Duration::from_secs(2), w + Duration::from_secs(2)));
    }

    #[test]
    fn a_sleep_checks_at_once_even_in_a_backoff() {
        let (t, w) = clocks();
        let mut d = Watchdog::new();
        d.due(t, w);
        d.checked(t);
        d.failed(t);
        // Two seconds on both clocks: no sleep, and in the backoff.
        let (t2, w2) = (t + Duration::from_secs(2), w + Duration::from_secs(2));
        assert!(!d.due(t2, w2));
        // The monotonic clock moved 2 s, the wall clock an hour: it slept.
        let (t3, w3) = (t2 + Duration::from_secs(2), w2 + Duration::from_secs(3600));
        assert!(d.due(t3, w3));
        // Only once: the next look, with the clocks together, waits again.
        d.checked(t3);
        assert!(!d.due(t3 + Duration::from_secs(2), w3 + Duration::from_secs(2)));
    }

    #[test]
    fn a_gap_under_the_threshold_isnt_a_sleep() {
        let (t, w) = clocks();
        let mut d = Watchdog::new();
        d.due(t, w);
        d.checked(t);
        let t2 = t + Duration::from_secs(2);
        assert!(!d.due(t2, w + Duration::from_secs(2) + SLEPT));
        // A wall clock set back isn't one either.
        assert!(!d.due(t2 + Duration::from_secs(2), w - Duration::from_secs(3600)));
    }

    #[test]
    fn failed_starts_back_off_doubling_to_the_most() {
        let (t, w) = clocks();
        let mut d = Watchdog::new();
        let waits: Vec<Duration> = (0..10).map(|_| d.failed(t)).collect();
        assert_eq!(waits[0], BACKOFF_MIN);
        assert_eq!(waits[1], BACKOFF_MIN * 2);
        assert_eq!(waits[2], BACKOFF_MIN * 4);
        assert!(waits.windows(2).all(|p| p[1] >= p[0]));
        assert_eq!(*waits.last().unwrap(), BACKOFF_MAX);
        assert_eq!(d.failures(), 10);
        // Nothing before the wait is up, even with a lost connection.
        d.lost();
        assert!(!d.due(t + BACKOFF_MAX - Duration::from_secs(1), w));
        assert!(d.due(t + BACKOFF_MAX, w + BACKOFF_MAX));
        // Running again clears it.
        d.failed(t);
        d.running();
        d.lost();
        assert_eq!(d.failures(), 0);
        assert!(d.due(t + Duration::from_secs(1), w + Duration::from_secs(1)));
    }

    /// Bounded property: however looks, losses, checks, failures and
    /// sleeps interleave, a start never comes inside a backoff unless the
    /// machine slept, and never more often than the looks.
    #[test]
    fn no_start_inside_a_backoff_without_a_sleep() {
        use rand::{Rng, SeedableRng};
        let mut rng = rand::rngs::StdRng::seed_from_u64(85);
        for _ in 0..200 {
            let (mut t, mut w) = clocks();
            let mut d = Watchdog::new();
            let mut retry_at: Option<Instant> = None;
            for _ in 0..200 {
                let step = Duration::from_millis(rng.gen_range(0..5000));
                let slept = rng.gen_bool(0.02);
                t += step;
                w += step;
                if slept {
                    w += SLEPT + Duration::from_secs(rng.gen_range(1..10_000));
                }
                if rng.gen_bool(0.1) {
                    d.lost();
                }
                if d.due(t, w) {
                    assert!(
                        slept || retry_at.is_none_or(|r| t >= r),
                        "a start inside the backoff"
                    );
                    d.checked(t);
                    if rng.gen_bool(0.5) {
                        let wait = d.failed(t);
                        assert!((BACKOFF_MIN..=BACKOFF_MAX).contains(&wait));
                        retry_at = Some(t + wait);
                    } else {
                        d.running();
                        retry_at = None;
                    }
                }
            }
        }
    }

    #[test]
    fn it_starts_only_when_on_paired_not_stopped_and_not_running() {
        assert!(should_start(true, 1, false, false, true));
        assert!(!should_start(false, 1, false, false, true), "remote off");
        assert!(!should_start(true, 0, false, false, true), "no devices");
        assert!(
            !should_start(true, 1, true, false, true),
            "stopped on purpose"
        );
        assert!(!should_start(true, 1, false, true, true), "running");
        assert!(!should_start(true, 1, false, false, false), "not telchar");
    }
}
