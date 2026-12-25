// Rust guideline compliant 2026-12-25
//! Checked logical time, positive durations, and half-open intervals.

use core::num::NonZeroU64;

use crate::Tick;

/// A positive duration measured in logical ticks.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DurationTicks(NonZeroU64);

impl DurationTicks {
    /// Creates a duration, rejecting zero.
    pub const fn new(value: u64) -> Result<Self, TimeError> {
        match NonZeroU64::new(value) {
            Some(value) => Ok(Self(value)),
            None => Err(TimeError::ZeroDuration),
        }
    }

    /// Returns the positive number of ticks in this duration.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// The exclusive endpoint of an interval.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum End {
    /// A finite exclusive endpoint.
    Finite(Tick),
    /// All representable ticks at or after the interval start.
    Forever,
}

impl Ord for End {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        use core::cmp::Ordering;
        match (*self, *other) {
            (Self::Finite(a), Self::Finite(b)) => a.cmp(&b),
            (Self::Finite(_), Self::Forever) => Ordering::Less,
            (Self::Forever, Self::Finite(_)) => Ordering::Greater,
            (Self::Forever, Self::Forever) => Ordering::Equal,
        }
    }
}

impl PartialOrd for End {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// A nonempty half-open interval `[start, end)` in logical time.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Interval {
    start: Tick,
    end: End,
}

impl Interval {
    /// Constructs a nonempty interval, rejecting finite `start >= end`.
    pub const fn new(start: Tick, end: End) -> Result<Self, TimeError> {
        match end {
            End::Finite(finish) if start.get() >= finish.get() => Err(TimeError::InvalidInterval),
            _ => Ok(Self { start, end }),
        }
    }

    /// Constructs a finite nonempty interval `[start, end)`.
    pub const fn finite(start: Tick, end: Tick) -> Result<Self, TimeError> {
        Self::new(start, End::Finite(end))
    }

    /// Constructs an indefinite interval `[start, Forever)`.
    #[must_use]
    pub const fn forever(start: Tick) -> Self {
        Self {
            start,
            end: End::Forever,
        }
    }

    /// Returns the inclusive start tick.
    #[must_use]
    pub const fn start(self) -> Tick {
        self.start
    }

    /// Returns the exclusive endpoint.
    #[must_use]
    pub const fn end(self) -> End {
        self.end
    }

    /// Returns whether this interval contains the supplied tick.
    #[must_use]
    pub const fn contains_tick(self, tick: Tick) -> bool {
        if tick.get() < self.start.get() {
            return false;
        }
        match self.end {
            End::Finite(end) => tick.get() < end.get(),
            End::Forever => true,
        }
    }

    /// Returns whether this interval overlaps another interval.
    #[must_use]
    pub const fn overlaps(self, other: Self) -> bool {
        self.start_before_end(other.start, self.end)
            && other.start_before_end(self.start, other.end)
    }

    const fn start_before_end(self, start: Tick, end: End) -> bool {
        match end {
            End::Finite(finish) => start.get() < finish.get(),
            End::Forever => true,
        }
    }

    /// Returns whether this interval contains the complete other interval.
    #[must_use]
    pub const fn contains_interval(self, other: Self) -> bool {
        self.start.get() <= other.start.get() && end_at_least(self.end, other.end)
    }

    /// Returns the nonempty intersection, if the intervals overlap.
    #[must_use]
    pub fn intersection(self, other: Self) -> Option<Self> {
        let start = self.start.max(other.start);
        let end = self.end.min(other.end);
        Self::new(start, end).ok()
    }
}

const fn end_at_least(left: End, right: End) -> bool {
    match (left, right) {
        (End::Forever, _) => true,
        (End::Finite(_), End::Forever) => false,
        (End::Finite(a), End::Finite(b)) => a.get() >= b.get(),
    }
}

/// Errors from checked time model construction and arithmetic.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimeError {
    /// A finite interval has `start >= end`.
    InvalidInterval,
    /// A duration is zero.
    ZeroDuration,
    /// Adding a positive duration would exceed `u64::MAX`.
    Overflow,
}

impl core::fmt::Display for TimeError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidInterval => formatter.write_str("interval start must precede its end"),
            Self::ZeroDuration => formatter.write_str("duration must be positive"),
            Self::Overflow => formatter.write_str("logical time overflow"),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for TimeError {}

impl Tick {
    /// Adds a positive duration using checked integer arithmetic.
    pub const fn checked_add(self, duration: DurationTicks) -> Result<Self, TimeError> {
        match self.get().checked_add(duration.get()) {
            Some(value) => Ok(Self::new(value)),
            None => Err(TimeError::Overflow),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_endpoints_and_max_tick_are_checked() {
        let finite = Interval::finite(Tick::new(4), Tick::new(8)).expect("valid interval");
        assert!(finite.contains_tick(Tick::new(4)));
        assert!(finite.contains_tick(Tick::new(7)));
        assert!(!finite.contains_tick(Tick::new(8)));
        assert!(!finite.overlaps(Interval::finite(Tick::new(8), Tick::new(9)).unwrap()));
        assert!(finite.overlaps(Interval::forever(Tick::new(7))));
        assert_eq!(
            Interval::finite(Tick::new(8), Tick::new(8)),
            Err(TimeError::InvalidInterval)
        );
        assert!(Interval::forever(Tick::new(u64::MAX)).contains_tick(Tick::new(u64::MAX)));
        assert_eq!(DurationTicks::new(0), Err(TimeError::ZeroDuration));
        assert_eq!(
            Tick::new(u64::MAX - 2).checked_add(DurationTicks::new(3).unwrap()),
            Err(TimeError::Overflow)
        );
    }
}
