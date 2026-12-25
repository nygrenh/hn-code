//! Inline terminal renderer: native scrollback holds finished history, and only
//! a short live region at the bottom is redrawn.
//!
//! [`Committer`] decides which transcript rows are final and prints each exactly
//! once above the live region; [`LiveRegion`] lays out the streaming tail, the
//! status line and the [`Composer`], or an [`ApprovalPrompt`] or [`ChoicePrompt`]
//! in its place, plus an optional [`QueuePanel`]
//! or [`CallsPanel`]. A [`PlanPrompt`] stands above the composer until it is given the keys. [`InlineTerminal`] paints both through a
//! [`TerminalBackend`], so tests can drive a terminal emulator instead of a TTY.
//! The renderer never uses the alternate screen and only appends to scrollback,
//! except for an explicit clear-and-replay (session or branch switch, reflow).
#![forbid(unsafe_code)]
#![deny(clippy::use_debug)]

error_base::define_error!(Error, ErrorKind, tui_inline_err { Io, Mode });

pub use approval::{
    ApprovalPrompt, ApprovalRequest, ArgsState, ChangeState, PromptAction, PromptKey, ScriptOrigin,
};
pub use backend::{StdoutBackend, TermSize, TerminalBackend};
pub use calls::{CallsAction, CallsPanel};
pub use choice::ChoicePrompt;
pub use committer::{Advance, Committer};
pub use composer::{Composer, ComposerAction, ComposerKey};
pub use guard::{CrosstermModes, TerminalGuard, TerminalModes, restore_terminal};
pub use live::{Focus, LiveFrame, LiveRegion};
pub use plan::{PlanAction, PlanPrompt, PlanRequest, put_aside};
pub use queue::{QueueAction, QueuePanel};
pub use quiet::{Answers, QUIET};
pub use terminal::{BellPolicy, InlineOptions, InlineTerminal, ResizePolicy};
pub use text::{Row, RowStyle, WrapWidth, sanitize, wrap};

mod approval;
mod backend;
mod calls;
mod choice;
mod committer;
mod composer;
mod error;
mod failure;
mod guard;
mod live;
mod plan;
mod queue;
mod quiet;
mod screen;
mod spill;
mod summary;
mod terminal;
mod text;
mod tool;
mod usage;

pub mod prelude;
pub mod re_exports;
