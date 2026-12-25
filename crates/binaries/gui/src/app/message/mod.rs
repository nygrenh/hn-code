//! Everything the UI reacts to.
use crate::prelude::*;

use std::sync::Arc;
use std::time::Instant;

use client_runtime::ClientSnapshot;
use client_state::re_exports::{ProjectId, SessionId};
use client_state::view::{ClientEvent, IntentId, Q};
use iced::widget::text_editor;
use iced::{keyboard, window};

use crate::approvals::ApprovalMsg;
use crate::connection::ConnMsg;
use crate::conversation::keys::RowKey;
use crate::dock::{Dir, Pane, SplitId, Target};
use crate::layouts::Which;
use crate::live::Live;
use crate::model::Model;
use crate::palette::PaletteMsg;
use crate::persist::LocalRecoveryId;
use crate::plans::PlanMsg;
use crate::profiles::ProfilesMsg;
use crate::projects::CatalogMsg;
use crate::queue::QueueMsg;
use crate::settings::SettingsMsg;

/// A UI event or a message from the client runtime.
#[derive(Clone, Debug)]
pub(crate) enum Message {
    /// The prompt logo's own events.
    Logo(crate::logo::LogoMsg),
    /// Timing from the root probe.
    Perf(crate::perf::PerfMsg),
    Noop,
    CopyText(Arc<str>),
    /// A clicked transcript link.
    OpenLink(String),
    LinkOpened(Result<(), Arc<Error>>),
    DismissLayer,
    FormAction {
        owner: super::LayerId,
        action: Box<Message>,
    },
    FormCancel(super::LayerId),
    Frame(Instant),
    ClockTick,
    ClockChanged(crate::connection::Clock),
    Key(keyboard::Event, iced::event::Status),
    CloseRequested(window::Id),
    CloseBarrier {
        window: window::Id,
        attempt: u64,
        deadline: Instant,
        receipts_checked: bool,
        result: Result<Arc<ClientSnapshot>, Arc<Error>>,
    },
    CloseSaved {
        window: window::Id,
        attempt: u64,
        result: Result<(), Arc<Error>>,
    },
    CloseProducerTimeout {
        window: window::Id,
        attempt: u64,
    },
    CloseShutdownFinished {
        window: window::Id,
        attempt: u64,
        result: Result<(), Arc<Error>>,
    },
    CloseConsent {
        window: window::Id,
        attempt: u64,
        consent: u64,
        proceed: bool,
    },
    WindowOpened(window::Id),
    WindowResized(window::Id, iced::Size),
    MonitorSize(window::Id, Option<iced::Size>),
    Palette(PaletteMsg),
    Command(super::CommandId),
    PaneMenu,
    Choices(super::layers::ChoiceMsg),
    Confirm(super::layers::ConfirmMsg),
    Settings(SettingsMsg),
    /// The masters pane.
    Connection(ConnMsg),
    ResetLayout,
    ApplyLayout(Which),
    SaveLayout,
    DeleteLayout(usize),
    Undo(super::UndoToken),
    FocusPane(Pane),
    TogglePane(Pane),
    PaneMaximize(Pane),
    Resize(SplitId, f32),
    DividerReleased,
    DropPane(Pane, Target),
    Activate(Pane),
    MovePane(Dir),
    ToggleSidebar,
    ToggleTheme,
    SelectSession(Q<SessionId>),
    ReplaceProfileKey(Q<client_state::re_exports::ProfileId>),
    ToggleProject(Q<ProjectId>),
    SearchChanged(String),
    Edit(text_editor::Action),
    /// The transcript neared an unbuilt turn, or started or stopped following.
    ChatScrolled,
    JumpLatest,
    ToggleRow(RowKey),
    UiStateSaved(Result<(), Arc<Error>>),
    /// The runtime started, or why it did not.
    Started(Result<Live, Arc<Error>>),
    /// A newer merged snapshot; replaces the model.
    Snapshot(Arc<Model>),
    /// Events were dropped before they reached the UI; replies may be among them.
    EventsMissed,
    /// An event of the client core.
    Client(ClientEvent),
    /// A runtime problem worth showing.
    Report(super::Event),
    /// The runtime stopped; nothing more arrives.
    RuntimeStopped,
    /// Sends the composer text to the active session.
    Send,
    /// Copies a retained message into an empty composer.
    RestoreDraft {
        session: Q<SessionId>,
        draft: IntentId,
    },
    /// Discards a retained copy of a submitted message.
    DiscardDraft {
        session: Q<SessionId>,
        draft: IntentId,
    },
    /// Copies locally recovered message text to the clipboard.
    CopyRecovered(LocalRecoveryId),
    RestoreRecovered(LocalRecoveryId),
    /// Requests confirmation before deleting a local recovery copy.
    DiscardRecovered(LocalRecoveryId),
    /// Stops the active session's running turn.
    Stop,
    /// An approval card event.
    Approval(ApprovalMsg),
    /// A plan card event.
    Plan(PlanMsg),
    /// Asks for a summary, or a marker event.
    Summary(crate::summaries::SummaryMsg),
    /// The question which model writes a summary.
    Choice(crate::choices::ChoiceMsg),
    /// Opens or closes the details of the used space.
    ContextDetails(bool),
    /// A script card event.
    Script(crate::conversation::script::ScriptMsg),
    /// A card or window focus event.
    Feedback(super::FeedbackMsg),
    /// A queue pane action.
    Queue(QueueMsg),
    /// Projects, session management, search, pickers and branch actions.
    Catalog(CatalogMsg),
    /// The model profile screen.
    Profiles(ProfilesMsg),
    /// Setup and its checklist.
    Setup(crate::setup::SetupMsg),
    NewSession(crate::new_session::NewSessionMsg),
    Folder(crate::folder_pick::FolderMsg),
    Defaults(crate::defaults::DefaultsMsg),
    /// The settings of a model server.
    ModelServer(crate::model_servers::ServerMsg),
    /// A session's scratch files.
    Files(crate::files::FilesMsg),
    /// A project's command environment.
    Environment(crate::environment::EnvironmentMsg),
}
