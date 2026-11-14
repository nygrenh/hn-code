//! Everything the UI reacts to.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Instant;

use client_state::re_exports::{BlockId, ProjectId, SessionId};
use client_state::view::Q;
use iced::widget::text_editor;
use iced::{keyboard, window};

use crate::dock::{Dir, Pane, SplitId, Target};
use crate::layouts::Which;
use crate::palette::PaletteMsg;
use crate::settings::SettingsMsg;

/// A UI event. Live client events join in P7.
#[derive(Clone, Debug)]
pub(crate) enum Message {
    Noop,
    Frame(Instant),
    Key(keyboard::Event),
    CloseRequested(window::Id),
    Palette(PaletteMsg),
    Settings(SettingsMsg),
    DismissNotice,
    ResetLayout,
    ApplyLayout(Which),
    SaveLayout,
    DeleteLayout(usize),
    FocusPane(Pane),
    TogglePane(Pane),
    PaneMaximize(Pane),
    Resize(SplitId, f32),
    DropPane(Pane, Target),
    Activate(Pane),
    MovePane(Dir),
    ToggleSidebar,
    ToggleTheme,
    SelectSession(Q<SessionId>),
    ToggleProject(Q<ProjectId>),
    SearchChanged(String),
    Edit(text_editor::Action),
    ChatScrolled(f32, f32),
    JumpLatest,
    ToggleBlock(Q<SessionId>, BlockId),
}
