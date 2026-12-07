#![expect(
    unused_imports,
    reason = "convention import; the prelude items are defined here"
)]
use crate::prelude::*;
use std::time::Duration;

/// SQLite `application_id` identifying which hn-code database a file is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApplicationId(i32);

impl ApplicationId {
    /// Master database ('TAUM').
    pub const MASTER: Self = Self(0x5441_554D);
    /// Session database ('TAUS').
    pub const SESSION: Self = Self(0x5441_5553);
    /// Client cache database ('TAUC').
    pub const CLIENT: Self = Self(0x5441_5543);

    /// Wraps a raw id; zero is rejected because it means "unset" in SQLite.
    #[must_use]
    pub fn new(raw: i32) -> Option<Self> {
        (raw != 0).then_some(Self(raw))
    }

    #[must_use]
    pub fn get(self) -> i32 {
        self.0
    }
}

/// Durability level for WAL commits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Synchronous {
    /// `synchronous=FULL`: fsync on every commit.
    Full,
    /// `synchronous=NORMAL`: the last commit may be lost on power failure.
    Normal,
}

/// Required connection-local settings for one kind of hn-code database.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Pragmas {
    application_id: ApplicationId,
    synchronous: Synchronous,
    busy_timeout: Duration,
    journal_size_limit: u64,
    max_connections: u32,
}

impl Pragmas {
    const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
    const JOURNAL_SIZE_LIMIT: u64 = 64 * 1024 * 1024;

    fn preset(application_id: ApplicationId, synchronous: Synchronous) -> Self {
        Self {
            application_id,
            synchronous,
            busy_timeout: Self::BUSY_TIMEOUT,
            journal_size_limit: Self::JOURNAL_SIZE_LIMIT,
            max_connections: 1,
        }
    }

    /// `master.db`: `synchronous=FULL`.
    #[must_use]
    pub fn master() -> Self {
        Self::preset(ApplicationId::MASTER, Synchronous::Full)
    }

    /// `session.db`: `synchronous=FULL`.
    #[must_use]
    pub fn session() -> Self {
        Self::preset(ApplicationId::SESSION, Synchronous::Full)
    }

    /// `client.db`: `synchronous=NORMAL`.
    #[must_use]
    pub fn client() -> Self {
        Self::preset(ApplicationId::CLIENT, Synchronous::Normal)
    }

    /// A custom database kind, for adapters outside the three presets.
    #[must_use]
    pub fn custom(application_id: ApplicationId, synchronous: Synchronous) -> Self {
        Self::preset(application_id, synchronous)
    }

    /// Sets the pool size (not a pragma; kept here so one value describes a
    /// database kind). Clamped to at least one connection.
    #[must_use]
    pub fn with_max_connections(mut self, max_connections: u32) -> Self {
        self.max_connections = max_connections.max(1);
        self
    }

    /// Sets `busy_timeout`.
    #[must_use]
    pub fn with_busy_timeout(mut self, busy_timeout: Duration) -> Self {
        self.busy_timeout = busy_timeout;
        self
    }

    #[must_use]
    pub fn application_id(&self) -> ApplicationId {
        self.application_id
    }

    #[must_use]
    pub fn synchronous(&self) -> Synchronous {
        self.synchronous
    }

    #[must_use]
    pub fn busy_timeout(&self) -> Duration {
        self.busy_timeout
    }

    #[must_use]
    pub fn journal_size_limit(&self) -> u64 {
        self.journal_size_limit
    }

    #[must_use]
    pub fn max_connections(&self) -> u32 {
        self.max_connections
    }
}
