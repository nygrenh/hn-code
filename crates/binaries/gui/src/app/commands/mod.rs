//! Commands shared by the shell, palette and keyboard.
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::{MasterPhase, Q};
use iced::Task;
use iced::keyboard::{Key, Modifiers, key::Named};

use crate::dock::{Dir, Pane};
use crate::icons::Icon;
use crate::layouts::{self, Which};
use crate::palette::{Lead, PaletteMsg, Section};
use crate::settings::SettingsMsg;

use super::{App, Message};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CommandId {
    Palette,
    Session(Q<SessionId>),
    TogglePane(Pane),
    FocusPane(Pane),
    MovePane(Dir),
    MaximizePane(Pane),
    PaneMenu,
    ResetLayout,
    ApplyLayout(Which),
    SaveLayout,
    DeleteLayout(usize),
    ToggleTheme,
    ToggleSidebar,
    Settings,
    Profiles,
    AddMaster,
    NewSession,
    Defaults,
    SessionSettings(Q<SessionId>),
    ScratchFiles(Q<SessionId>),
    ConnectDevice,
    NextApproval,
    Send,
    Stop,
    /// Asks for a summary of the open session.
    Summarise,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Shortcut {
    Command(&'static str),
    Move(Dir),
    ComposerEnter,
}

impl Shortcut {
    fn matches(self, key: Key<&str>, modifiers: Modifiers) -> bool {
        match self {
            Self::Command(name) => {
                modifiers.command()
                    && !modifiers.alt()
                    && !modifiers.shift()
                    && key == Key::Character(name)
            }
            Self::Move(direction) => {
                let arrow = match direction {
                    Dir::Left => Named::ArrowLeft,
                    Dir::Right => Named::ArrowRight,
                    Dir::Up => Named::ArrowUp,
                    Dir::Down => Named::ArrowDown,
                };
                modifiers.alt()
                    && modifiers.shift()
                    && !modifiers.command()
                    && key == Key::Named(arrow)
            }
            Self::ComposerEnter => {
                !modifiers.shift()
                    && !modifiers.command()
                    && !modifiers.alt()
                    && key == Key::Named(Named::Enter)
            }
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Command("k") => "Ctrl K",
            Self::Command("b") => "Ctrl B",
            Self::Command("t") => "Ctrl T",
            Self::Command(",") => "Ctrl ,",
            Self::Command(".") => "Ctrl .",
            Self::Command("j") => "Ctrl J",
            Self::Command(_) => "",
            Self::Move(Dir::Left) => "Alt Shift ←",
            Self::Move(Dir::Right) => "Alt Shift →",
            Self::Move(Dir::Up) => "Alt Shift ↑",
            Self::Move(Dir::Down) => "Alt Shift ↓",
            Self::ComposerEnter => "Enter",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Availability {
    Ready,
    Disabled(&'static str),
}

pub(crate) struct Command {
    pub(crate) lead: Lead,
    pub(crate) section: Section,
    pub(crate) title: String,
    pub(crate) detail: String,
    pub(crate) hint: Option<&'static str>,
    pub(crate) availability: Availability,
}

impl CommandId {
    const GLOBAL_SHORTCUTS: [Self; 10] = [
        Self::Palette,
        Self::ToggleSidebar,
        Self::ToggleTheme,
        Self::Settings,
        Self::Stop,
        Self::NextApproval,
        Self::MovePane(Dir::Left),
        Self::MovePane(Dir::Right),
        Self::MovePane(Dir::Up),
        Self::MovePane(Dir::Down),
    ];

    const fn shortcut(self) -> Option<Shortcut> {
        match self {
            Self::Palette => Some(Shortcut::Command("k")),
            Self::ToggleSidebar => Some(Shortcut::Command("b")),
            Self::ToggleTheme => Some(Shortcut::Command("t")),
            Self::Settings => Some(Shortcut::Command(",")),
            Self::Stop => Some(Shortcut::Command(".")),
            Self::NextApproval => Some(Shortcut::Command("j")),
            Self::MovePane(direction) => Some(Shortcut::Move(direction)),
            Self::Send => Some(Shortcut::ComposerEnter),
            Self::Session(_)
            | Self::TogglePane(_)
            | Self::FocusPane(_)
            | Self::MaximizePane(_)
            | Self::PaneMenu
            | Self::ResetLayout
            | Self::ApplyLayout(_)
            | Self::SaveLayout
            | Self::DeleteLayout(_)
            | Self::Profiles
            | Self::AddMaster
            | Self::NewSession
            | Self::Defaults
            | Self::SessionSettings(_)
            | Self::ScratchFiles(_)
            | Self::ConnectDevice
            | Self::Summarise => None,
        }
    }

    pub(crate) fn from_key(key: Key<&str>, modifiers: Modifiers) -> Option<Self> {
        Self::GLOBAL_SHORTCUTS.into_iter().find(|id| {
            id.shortcut()
                .is_some_and(|s| s.matches(key.clone(), modifiers))
        })
    }

    pub(crate) fn matches_key(self, key: Key<&str>, modifiers: Modifiers) -> bool {
        self.shortcut()
            .is_some_and(|shortcut| shortcut.matches(key, modifiers))
    }

    pub(crate) fn hint(self) -> Option<&'static str> {
        self.shortcut().map(Shortcut::hint)
    }

    pub(crate) fn press(self) -> Message {
        Message::Command(self)
    }
}

impl App {
    pub(crate) fn command(&self, id: CommandId) -> Command {
        use CommandId::*;
        use Lead::Icon as Glyph;
        use Section::{Appearance, Layout, Panes, Sessions};
        let available = |ok, why| {
            if ok {
                Availability::Ready
            } else {
                Availability::Disabled(why)
            }
        };
        let ok = Availability::Ready;
        let (lead, section, title, detail, availability) = match id {
            Palette => (
                Glyph(Icon::Search),
                Appearance,
                "Command palette".into(),
                String::new(),
                ok,
            ),
            Session(session) => {
                if let Some(row) = self.model.row(session) {
                    let mut detail = self
                        .model
                        .project_of(row)
                        .map_or_else(String::new, |p| p.name.clone());
                    if self.active == Some(session) {
                        detail.push_str(" (current)");
                    }
                    (
                        Lead::Dot(row.status),
                        Sessions,
                        crate::labels::with_master(
                            &self.model,
                            row.id.master(),
                            crate::labels::session_label(&self.model, row, true),
                        ),
                        detail,
                        ok,
                    )
                } else {
                    (
                        Glyph(Icon::MessageOff),
                        Sessions,
                        "Session".into(),
                        String::new(),
                        Availability::Disabled("This session is no longer listed"),
                    )
                }
            }
            TogglePane(pane) => {
                let shown = self.workbench.is_visible(pane);
                let state = available(
                    !shown || self.workbench.visible_count() > 1,
                    "Keep at least one pane open",
                );
                let title = format!("{} {}", if shown { "Hide" } else { "Show" }, pane.title());
                (Glyph(pane_icon(pane)), Panes, title, String::new(), state)
            }
            FocusPane(pane) => {
                let title = format!("Focus {}", pane.title());
                let detail = if self.workbench.active() == pane {
                    "active".into()
                } else {
                    String::new()
                };
                (Glyph(Icon::Crosshair), Panes, title, detail, ok)
            }
            PaneMenu => (
                Glyph(Icon::Layout),
                Panes,
                "Panes".into(),
                String::new(),
                ok,
            ),
            MaximizePane(pane) => (
                Glyph(Icon::Maximize),
                Panes,
                if self.workbench.maximized() == Some(pane) {
                    "Restore pane size".into()
                } else {
                    "Maximize pane".into()
                },
                String::new(),
                ok,
            ),
            MovePane(direction) => {
                let word = match direction {
                    Dir::Left => "left",
                    Dir::Right => "right",
                    Dir::Up => "up",
                    Dir::Down => "down",
                };
                let neighbor = self.workbench.neighbor(direction).is_some();
                (
                    Glyph(Icon::Move),
                    Layout,
                    format!("Move {} {word}", self.workbench.active().title()),
                    String::new(),
                    available(neighbor, "No pane in that direction"),
                )
            }
            ApplyLayout(which) => {
                let builtins = layouts::builtin();
                let layout = match which {
                    Which::Builtin(i) => builtins.get(i),
                    Which::Saved(i) => self.workbench.saved().get(i),
                };
                let title = layout.map_or_else(
                    || "Apply layout".into(),
                    |layout| format!("Layout: {}", layout.name),
                );
                let detail = layout
                    .filter(|layout| {
                        layout.is_current(self.workbench.tree(), &self.workbench.shown())
                    })
                    .map_or("", |_| "current");
                (
                    Glyph(Icon::Columns),
                    Layout,
                    title,
                    detail.into(),
                    available(layout.is_some(), "This layout is no longer saved"),
                )
            }
            DeleteLayout(i) => {
                let name = self
                    .workbench
                    .saved()
                    .get(i)
                    .map(|layout| layout.name.as_str());
                (
                    Glyph(Icon::Trash),
                    Layout,
                    name.map_or_else(
                        || "Delete layout".into(),
                        |name| format!("Delete layout: {name}"),
                    ),
                    String::new(),
                    available(name.is_some(), "This layout is no longer saved"),
                )
            }
            SaveLayout => (
                Glyph(Icon::Save),
                Layout,
                "Save current layout".into(),
                String::new(),
                ok,
            ),
            ResetLayout => (
                Glyph(Icon::Refresh),
                Layout,
                "Reset layout".into(),
                String::new(),
                ok,
            ),
            ToggleTheme => (
                Glyph(if self.appearance.dark() {
                    Icon::Sun
                } else {
                    Icon::Moon
                }),
                Appearance,
                "Toggle theme".into(),
                if self.appearance.dark() {
                    "dark".into()
                } else {
                    "light".into()
                },
                ok,
            ),
            ToggleSidebar => (
                Glyph(Icon::Sidebar),
                Appearance,
                "Toggle sidebar".into(),
                String::new(),
                ok,
            ),
            Settings => (
                Glyph(Icon::Sliders),
                Appearance,
                "Open settings".into(),
                String::new(),
                ok,
            ),
            AddMaster => (
                Glyph(Icon::Server),
                Section::Connect,
                "Add master".into(),
                "Connect to another master".into(),
                ok,
            ),
            Profiles => (
                Glyph(Icon::Cpu),
                Section::Connect,
                "Model profiles".into(),
                "Add or edit the models sessions use".into(),
                ok,
            ),
            ConnectDevice => (
                Glyph(Icon::Monitor),
                Section::Connect,
                "Connect another device".into(),
                "Create a connection link".into(),
                available(
                    self.model
                        .masters
                        .iter()
                        .any(|master| master.phase == MasterPhase::Ready),
                    "Connect a master first",
                ),
            ),
            NewSession => (
                Glyph(Icon::MessagePlus),
                Sessions,
                "New session".into(),
                "Start a session in a project".into(),
                ok,
            ),
            Defaults => (
                Glyph(Icon::Shield),
                Sessions,
                "Session defaults".into(),
                "Mode, permissions and model for new sessions".into(),
                ok,
            ),
            SessionSettings(session) => (
                Glyph(Icon::Tune),
                Sessions,
                "Session settings".into(),
                "Model, mode and approval timeout".into(),
                available(
                    self.model.transcript(session).is_some(),
                    "Open the session first",
                ),
            ),
            ScratchFiles(_) => (
                Glyph(Icon::Folder),
                Sessions,
                client_present::scratch_title().into(),
                client_present::scratch_about().into(),
                ok,
            ),
            NextApproval => (
                Glyph(Icon::Check),
                Sessions,
                client_present::next_waiting().into(),
                "Move to the next call, plan or question that waits for you".into(),
                available(
                    self.has_approvals() || self.has_plans() || self.choice_elsewhere().is_some(),
                    "Nothing waits for you",
                ),
            ),
            Send => (
                Glyph(Icon::ArrowUp),
                Sessions,
                "Send message".into(),
                String::new(),
                available(
                    self.can_send(),
                    if self.choice_covers() {
                        "Choose who writes the summary first"
                    } else {
                        "Write a message and connect to a session"
                    },
                ),
            ),
            Stop => (
                Glyph(Icon::Square),
                Sessions,
                "Stop work".into(),
                String::new(),
                self.stop_blocked().map_or(ok, Availability::Disabled),
            ),
            Summarise => (
                Glyph(Icon::Fold),
                Sessions,
                client_present::summarise_label().into(),
                client_present::summarise_effect().into(),
                self.summarise_blocked().map_or(ok, Availability::Disabled),
            ),
        };
        Command {
            lead,
            section,
            title,
            detail,
            hint: id.hint(),
            availability,
        }
    }

    pub(crate) fn run_command(&mut self, id: CommandId) -> Task<Message> {
        if self.command(id).availability != Availability::Ready {
            return Task::none();
        }
        self.update(id.action())
    }

    /// The position of the active pane among [`Self::pane_choices`].
    pub(crate) fn pane_picked(&self) -> usize {
        Pane::ALL
            .into_iter()
            .filter(|pane| pane.is_built())
            .position(|pane| pane == self.workbench.active())
            .unwrap_or_default()
    }

    pub(crate) fn pane_choices(&self) -> Vec<crate::app::layers::ChoiceEntry> {
        Pane::ALL
            .into_iter()
            .filter(|pane| pane.is_built())
            .map(|pane| {
                let id = CommandId::FocusPane(pane);
                let command = self.command(id);
                crate::app::layers::ChoiceEntry {
                    label: command.title,
                    state: match command.availability {
                        Availability::Ready => crate::app::layers::ChoiceState::Enabled(id.press()),
                        Availability::Disabled(reason) => {
                            crate::app::layers::ChoiceState::Disabled(
                                client_present::Wording::label(reason),
                            )
                        }
                    },
                }
            })
            .collect()
    }
}

pub(crate) const fn pane_icon(pane: Pane) -> Icon {
    match pane {
        Pane::Conversation => Icon::Message,
        Pane::Queue => Icon::List,
        Pane::Changes => Icon::Diff,
        Pane::Activity => Icon::Bell,
        Pane::Editor => Icon::FileCode,
        Pane::Terminal => Icon::Terminal,
    }
}

impl CommandId {
    pub(super) fn action(self) -> Message {
        match self {
            Self::Palette => Message::Palette(PaletteMsg::Toggle),
            Self::PaneMenu => Message::PaneMenu,
            Self::Send => Message::Send,
            Self::Stop => Message::Stop,
            Self::Summarise => Message::Summary(crate::summaries::SummaryMsg::Ask(None)),
            Self::NextApproval => Message::Approval(crate::approvals::ApprovalMsg::Next),
            Self::MaximizePane(pane) => Message::PaneMaximize(pane),
            Self::Session(id) => Message::SelectSession(id),
            Self::TogglePane(k) => Message::TogglePane(k),
            Self::FocusPane(k) => Message::FocusPane(k),
            Self::MovePane(d) => Message::MovePane(d),
            Self::ResetLayout => Message::ResetLayout,
            Self::ApplyLayout(w) => Message::ApplyLayout(w),
            Self::SaveLayout => Message::SaveLayout,
            Self::DeleteLayout(i) => Message::DeleteLayout(i),
            Self::ToggleTheme => Message::ToggleTheme,
            Self::ToggleSidebar => Message::ToggleSidebar,
            Self::Settings => Message::Settings(SettingsMsg::Toggle),
            Self::Profiles => Message::Profiles(crate::profiles::ProfilesMsg::Open),
            Self::NewSession => Message::NewSession(crate::new_session::NewSessionMsg::Open),
            Self::Defaults => Message::Defaults(crate::defaults::DefaultsMsg::Open),
            Self::SessionSettings(session) => {
                Message::Catalog(crate::projects::CatalogMsg::Wizard(
                    crate::projects::wizard::WizardMsg::Open(session),
                ))
            }
            Self::ScratchFiles(session) => Message::Files(crate::files::FilesMsg::Open(
                session,
                crate::files::Place::Folder,
            )),
            Self::AddMaster => Message::Connection(crate::connection::ConnMsg::AddOpen),
            Self::ConnectDevice => Message::Connection(crate::connection::ConnMsg::ConnectDevice),
        }
    }
}

impl App {
    pub(crate) fn command_icon<'a>(
        &self,
        id: CommandId,
        ctx: crate::ui::Ctx,
        selected: bool,
        position: crate::ui::TipPosition,
    ) -> iced::Element<'a, Message> {
        self.command_action(id, selected, position).view(ctx)
    }

    pub(crate) fn command_action(
        &self,
        id: CommandId,
        selected: bool,
        position: crate::ui::TipPosition,
    ) -> crate::ui::Action {
        use crate::ui::{Action, ActionKind, ActionState, Tip};

        let command = self.command(id);
        let glyph = match command.lead {
            Lead::Icon(icon) => icon,
            Lead::Dot(_) => Icon::Message,
        };
        let state = match command.availability {
            Availability::Ready => ActionState::Enabled(id.press()),
            Availability::Disabled(reason) => {
                ActionState::Disabled(client_present::Wording::label(reason))
            }
        };
        let mut tip = Tip::new(command.title).position(position);
        if let Some(shortcut) = command.hint {
            tip = tip.shortcut(shortcut);
        }
        match id {
            // Send is the composer's one filled action; Stop is a labelled secondary.
            CommandId::Summarise => {
                let tip = tip.detail(command.detail);
                Action::icon_only(glyph, tip, ActionKind::Ghost, state)
            }
            CommandId::Send => Action::icon_only(glyph, tip, ActionKind::Primary, state),
            CommandId::Stop => Action::new("Stop", ActionKind::Secondary, state)
                .icon(glyph)
                .tip(tip),
            _ => Action::icon_only(glyph, tip, ActionKind::Ghost, state).selected(selected),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    use super::*;
    use std::collections::HashSet;

    #[test]
    fn registry_commands_that_remove_layout_state_have_undo_policy() {
        use CommandId::*;

        // Exhaustive so a new command has to be assessed for loss of saved state.
        fn removes_layout_state(command: CommandId) -> bool {
            match command {
                ResetLayout | DeleteLayout(_) => true,
                Palette | Session(_) | TogglePane(_) | FocusPane(_) | MovePane(_)
                | MaximizePane(_) | PaneMenu | ApplyLayout(_) | SaveLayout | ToggleTheme
                | ToggleSidebar | Settings | Profiles | AddMaster | NewSession | Defaults
                | SessionSettings(_) | ScratchFiles(_) | ConnectDevice | NextApproval | Send
                | Stop | Summarise => false,
            }
        }

        let model = crate::demo::model().unwrap();
        let session = model.newest().unwrap();
        let mut app = App::new(model, crate::persist::UiState::default(), true, None);
        drop(app.run_command(SaveLayout));
        let actions = app
            .palette_entries()
            .into_iter()
            .map(|entry| entry.cmd)
            .chain([Palette, PaneMenu, SessionSettings(session), Send, Stop])
            .filter(|command| removes_layout_state(*command))
            .collect::<Vec<_>>();
        assert_eq!(actions.len(), 2);
        assert!(actions.contains(&ResetLayout));
        assert!(actions.contains(&DeleteLayout(0)));
        assert!(actions.into_iter().all(|command| matches!(
            command.action(),
            Message::ResetLayout | Message::DeleteLayout(_)
        )));
    }

    #[test]
    fn commands_have_unique_ids_and_shortcuts_and_palette_uses_their_labels() {
        let app = App::new(
            crate::model::Model::default(),
            crate::persist::UiState::default(),
            true,
            None,
        );
        let mut hints = HashSet::new();
        for (index, id) in CommandId::GLOBAL_SHORTCUTS.iter().enumerate() {
            assert!(
                CommandId::GLOBAL_SHORTCUTS
                    .iter()
                    .take(index)
                    .all(|other| other != id)
            );
            assert!(hints.insert(id.hint().unwrap()));
            assert_eq!(id.hint(), app.command(*id).hint);
        }
        let entries = app.palette_entries();
        for (index, entry) in entries.iter().enumerate() {
            let command = app.command(entry.cmd);
            assert!(
                entries
                    .iter()
                    .take(index)
                    .all(|other| other.cmd != entry.cmd)
            );
            assert_eq!(entry.title, command.title);
            assert_eq!(entry.hint, command.hint.unwrap_or_default());
            assert_eq!(Availability::Ready, command.availability);
        }
    }

    #[test]
    fn unbuilt_panes_are_hidden_from_palette_and_pane_menu() {
        let app = App::new(
            crate::model::Model::default(),
            crate::persist::UiState::default(),
            true,
            None,
        );
        let choices = app.pane_choices();
        assert_eq!(
            choices.len(),
            Pane::ALL.iter().filter(|p| p.is_built()).count()
        );
        for pane in Pane::ALL.into_iter().filter(|p| !p.is_built()) {
            assert!(!choices.iter().any(|e| e.label.contains(pane.title())));
            for id in [CommandId::TogglePane(pane), CommandId::FocusPane(pane)] {
                assert!(!app.palette_entries().iter().any(|entry| entry.cmd == id));
            }
        }
    }

    #[test]
    fn dispatch_rechecks_availability_of_stale_commands() {
        let mut app = App::new(
            crate::model::Model::default(),
            crate::persist::UiState::default(),
            true,
            None,
        );
        let pane = Pane::Conversation;
        app.workbench.set(
            app.workbench.tree().clone(),
            crate::dock::Panes::from_fn(|p| p == pane),
        );
        assert!(matches!(
            app.command(CommandId::TogglePane(pane)).availability,
            Availability::Disabled(_)
        ));
        drop(app.run_command(CommandId::TogglePane(pane)));
        assert!(app.workbench.is_visible(pane));
        assert!(
            !app.palette_entries()
                .iter()
                .any(|entry| entry.cmd == CommandId::TogglePane(pane))
        );
    }
    #[test]
    fn unrelated_command_families_use_distinct_icons() {
        use CommandId::*;

        let model = crate::demo::model().unwrap();
        let session = model.newest().unwrap();
        let app = App::new(model, crate::persist::UiState::default(), true, None);
        let commands = [
            Palette,
            FocusPane(Pane::Conversation),
            MovePane(Dir::Left),
            MaximizePane(Pane::Conversation),
            PaneMenu,
            ResetLayout,
            ApplyLayout(Which::Builtin(0)),
            SaveLayout,
            DeleteLayout(0),
            ToggleTheme,
            ToggleSidebar,
            Settings,
            Profiles,
            AddMaster,
            NewSession,
            Defaults,
            SessionSettings(session),
            ScratchFiles(session),
            ConnectDevice,
            NextApproval,
            Send,
            Stop,
            Summarise,
        ];
        let mut icons = Vec::new();
        for id in commands.into_iter().chain(Pane::ALL.map(TogglePane)) {
            let Lead::Icon(icon) = app.command(id).lead else {
                panic!("{id:?} needs an icon");
            };
            assert!(!icons.contains(&icon), "{id:?} reuses {icon:?}");
            icons.push(icon);
        }
    }
}
