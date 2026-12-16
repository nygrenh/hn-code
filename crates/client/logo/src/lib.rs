//! The animated terminal-prompt logo: a sans-I/O engine.
//!
//! A [`State`] maps to a [`Scene`], and [`resting`] draws the scene. Those frames never
//! vary. Variety lives in sequences: a [`Director`] turns state changes into moments,
//! picks a variant and compiles it into a [`Timeline`] that always lands on the resting
//! frame. The clock and the random seed are injected.
#![forbid(unsafe_code)]
#![deny(clippy::use_debug)]

pub use catalog::{Tier, VariantId, VariantInfo, variants};
pub use director::{Director, Show, Stage, Viewing, Visibility};
pub use event::{Answer, Cue, Event, Moment, Priority, Toggle};
pub use frame::{Cursor, CursorShape, Frame, Span, Tone};
pub use line::{frame, resting};
pub use memory::{Ambient, Memory, Seen};
pub use object::Object;
pub use question::{Action, ApprovalKey, Pending, Phrasing, Question};
pub use rehearse::rehearse;
pub use scene::{Prompt, Scene, Sign};
pub use state::{Activity, Failure, Link, Mode, SessionKey, State, Trust};
pub use text::Reason;
pub use timeline::{Effect, Sample, Timeline};
pub use units::{Cells, Day, Motion, Now, Seed, Stamp, Tick};

mod cadence;
mod catalog;
mod compile;
mod director;
mod event;
mod frame;
mod line;
mod memory;
mod object;
mod prelude;
mod question;
mod rehearse;
mod rng;
mod scene;
mod select;
mod state;
mod step;
mod text;
mod timeline;
mod units;

#[cfg(test)]
mod tests;
