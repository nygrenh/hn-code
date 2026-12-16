//! Units and injected inputs: widths, clocks, seed and the motion preference.
use crate::prelude::*;

/// A width in monospace cells.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Cells(u16);

impl Cells {
    /// The sidebar at its default width.
    pub const SIDEBAR: Self = Self(22);
    /// Room for the collapsed forms only.
    pub const COLLAPSED: Self = Self(3);
    /// The narrowest width that holds `› hn-code` and its cursor.
    const FULL: u16 = 10;

    /// A width of `cells`.
    pub const fn new(cells: u16) -> Self {
        Self(cells)
    }

    /// The number of cells.
    pub const fn get(self) -> u16 {
        self.0
    }

    /// Whether the name does not fit, so only collapsed forms are drawn.
    pub const fn is_collapsed(self) -> bool {
        self.0 < Self::FULL
    }
}

/// Monotonic time since an epoch the host picks; drives playback.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct Tick(Duration);

impl Tick {
    /// The time `since` the host's epoch.
    pub const fn new(since: Duration) -> Self {
        Self(since)
    }

    /// Time since the epoch.
    pub const fn since_epoch(self) -> Duration {
        self.0
    }

    /// Time elapsed since `earlier`, zero if `earlier` is later.
    pub const fn since(self, earlier: Self) -> Duration {
        self.0.saturating_sub(earlier.0)
    }

    /// This tick moved `by` later.
    pub const fn after(self, by: Duration) -> Self {
        Self(self.0.saturating_add(by))
    }
}

/// Wall-clock seconds since the Unix epoch; cooldowns outlive a run.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct Stamp(u64);

impl Stamp {
    /// The moment `secs` after the Unix epoch.
    pub const fn new(secs: u64) -> Self {
        Self(secs)
    }

    /// Seconds since the Unix epoch.
    pub const fn secs(self) -> u64 {
        self.0
    }

    /// Time elapsed since `earlier`, zero if the clock went back.
    pub const fn since(self, earlier: Self) -> Duration {
        Duration::from_secs(self.0.saturating_sub(earlier.0))
    }
}

/// A local calendar day, counted from an arbitrary origin.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct Day(i64);

impl Day {
    /// Day number `number`.
    pub const fn new(number: i64) -> Self {
        Self(number)
    }

    /// The day number.
    pub const fn number(self) -> i64 {
        self.0
    }
}

/// One reading of every clock, taken by the host.
#[derive(Clone, Copy, Debug, Default)]
pub struct Now {
    /// Monotonic time.
    pub tick: Tick,
    /// Wall-clock time.
    pub stamp: Stamp,
    /// The local day.
    pub day: Day,
}

/// The seed of this installation's variety.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Seed(pub u64);

/// The motion preference.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Motion {
    /// Sequences play and the working cursor blinks.
    #[default]
    Full,
    /// Every sequence is empty and nothing blinks.
    Reduced,
}
