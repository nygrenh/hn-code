//! What happened, what variants subscribe to, and how urgent it is.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::text::Reason;

pub(crate) use derive::derive;

mod derive;

/// The real answer to an approval.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answer {
    /// Allowed.
    Yes,
    /// Denied.
    No,
}

/// A setting the user can flip.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Toggle {
    /// Permissions.
    Trust,
    /// Session mode.
    Mode,
}

/// What two states cannot show; the host passes these beside the state they belong to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cue {
    /// The app started.
    Launched,
    /// The question that just left was answered.
    Answered(Answer),
    /// A turn failed.
    Failed(Reason),
    /// A turn the user stopped has ended.
    Interrupted,
    /// The change is the user's own doing, so it may be acted out.
    ByUser(Toggle),
    /// The user started a session.
    NewSession,
    /// Light and dark swapped.
    ThemeSwitched,
    /// The user stopped the master.
    MasterStopped,
}

/// Something that happened, with what a sequence needs to say about it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    /// The app started.
    Launched,
    /// The connection dropped.
    Disconnected,
    /// The user stopped the master.
    MasterStopped,
    /// The connection came back.
    Reconnected,
    /// A question arrived.
    Asked,
    /// One question gave way to the next.
    AskedNext(Option<Answer>),
    /// The question was answered.
    Answered(Answer),
    /// A turn failed.
    Failed(Reason),
    /// A stopped turn ended.
    Interrupted,
    /// The user entered root mode.
    EnteredRoot,
    /// The user left root mode.
    LeftRoot,
    /// The user changed the mode.
    ChangedMode,
    /// A new session.
    NewSession,
    /// Light and dark swapped.
    ThemeSwitched,
    /// Work began.
    WorkStarted,
    /// Work ended.
    WorkFinished,
    /// Nothing has happened for a long while.
    Idle,
}

/// What variants subscribe to.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Moment {
    /// Start of the app.
    Launch,
    /// Work begins.
    WorkStart,
    /// Work ends.
    WorkDone,
    /// A question arrives.
    Ask,
    /// The next question.
    AskNext,
    /// An answer.
    Answer,
    /// A failure.
    Fail,
    /// An interruption.
    Interrupt,
    /// Root mode on.
    RootIn,
    /// Root mode off.
    RootOut,
    /// Another mode.
    ModeChange,
    /// A new session.
    NewSession,
    /// Another theme.
    Theme,
    /// Connection lost.
    Disconnect,
    /// Master stopped.
    MasterStop,
    /// Connection back.
    Reconnect,
    /// A long quiet.
    Idle,
}

/// Urgency, lowest first.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Priority {
    /// Random effects: dropped unless all is quiet.
    Ambient,
    /// Start, finish, reconnect: may wait briefly.
    Lifecycle,
    /// The echo of something the user did.
    Echo,
    /// Something needs the user.
    Attention,
    /// The connection: cuts everything.
    Connection,
}

impl Event {
    /// The moment variants subscribe to.
    pub const fn moment(self) -> Moment {
        match self {
            Self::Launched => Moment::Launch,
            Self::Disconnected => Moment::Disconnect,
            Self::MasterStopped => Moment::MasterStop,
            Self::Reconnected => Moment::Reconnect,
            Self::Asked => Moment::Ask,
            Self::AskedNext(_) => Moment::AskNext,
            Self::Answered(_) => Moment::Answer,
            Self::Failed(_) => Moment::Fail,
            Self::Interrupted => Moment::Interrupt,
            Self::EnteredRoot => Moment::RootIn,
            Self::LeftRoot => Moment::RootOut,
            Self::ChangedMode => Moment::ModeChange,
            Self::NewSession => Moment::NewSession,
            Self::ThemeSwitched => Moment::Theme,
            Self::WorkStarted => Moment::WorkStart,
            Self::WorkFinished => Moment::WorkDone,
            Self::Idle => Moment::Idle,
        }
    }
}

impl Moment {
    /// Every moment.
    pub const ALL: [Self; 17] = [
        Self::Launch,
        Self::WorkStart,
        Self::WorkDone,
        Self::Ask,
        Self::AskNext,
        Self::Answer,
        Self::Fail,
        Self::Interrupt,
        Self::RootIn,
        Self::RootOut,
        Self::ModeChange,
        Self::NewSession,
        Self::Theme,
        Self::Disconnect,
        Self::MasterStop,
        Self::Reconnect,
        Self::Idle,
    ];

    /// A stable name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Launch => "launch",
            Self::WorkStart => "work-start",
            Self::WorkDone => "work-done",
            Self::Ask => "ask",
            Self::AskNext => "ask-next",
            Self::Answer => "answer",
            Self::Fail => "fail",
            Self::Interrupt => "interrupt",
            Self::RootIn => "root-in",
            Self::RootOut => "root-out",
            Self::ModeChange => "mode",
            Self::NewSession => "new-session",
            Self::Theme => "theme",
            Self::Disconnect => "disconnect",
            Self::MasterStop => "master-stop",
            Self::Reconnect => "reconnect",
            Self::Idle => "idle",
        }
    }

    /// How urgent it is.
    pub const fn priority(self) -> Priority {
        match self {
            Self::Disconnect | Self::MasterStop => Priority::Connection,
            Self::Ask | Self::AskNext | Self::Fail => Priority::Attention,
            Self::Answer
            | Self::Interrupt
            | Self::RootIn
            | Self::RootOut
            | Self::ModeChange
            | Self::NewSession
            | Self::Theme => Priority::Echo,
            Self::Launch | Self::WorkStart | Self::WorkDone | Self::Reconnect => {
                Priority::Lifecycle
            }
            Self::Idle => Priority::Ambient,
        }
    }
}
