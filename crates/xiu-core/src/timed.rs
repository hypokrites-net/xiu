//! A slow step's time in the log: `label: 123.4 ms` from a monotonic clock, logged at info when the guard is dropped.
//! Used once per step (a start, a font load, a snapshot), never per frame.

use std::time::{Duration, Instant};

/// Logs `label: X.Y ms` when dropped, measured from its making.
#[must_use = "the step is timed until this guard is dropped"]
pub struct Timed {
    label: String,
    began: Instant,
}

impl Timed {
    /// Starts timing `label`.
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            began: Instant::now(),
        }
    }

    /// The time since it was made.
    pub fn elapsed(&self) -> Duration {
        self.began.elapsed()
    }

    /// Its line for `elapsed`: `label: 123.4 ms`.
    pub fn line(&self, elapsed: Duration) -> String {
        words(&self.label, elapsed)
    }
}

impl Drop for Timed {
    fn drop(&mut self) {
        log::info!("{}", self.line(self.elapsed()));
    }
}

/// `label: 123.4 ms` for `elapsed` (milliseconds with one decimal, from its microseconds).
pub fn words(label: &str, elapsed: Duration) -> String {
    format!("{label}: {:.1} ms", elapsed.as_secs_f64() * 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_steps_time_is_said_in_milliseconds_with_one_decimal() {
        assert_eq!(
            words("fonts", Duration::from_micros(123_456)),
            "fonts: 123.5 ms"
        );
        assert_eq!(
            words("start", Duration::from_micros(2_000)),
            "start: 2.0 ms"
        );
        assert_eq!(
            words("snapshot", Duration::from_secs(3)),
            "snapshot: 3000.0 ms"
        );
        let timed = Timed::new("x");
        assert!(
            timed.line(Duration::from_millis(5)) == "x: 5.0 ms"
                && timed.elapsed() < Duration::from_secs(60)
        );
    }
}
