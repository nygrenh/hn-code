//! Palette state, its entries for the current app, and its update logic.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::{Duration, Instant};

use iced::Task;
use iced::advanced::widget::{self as advanced, operation::focusable};
use iced::widget::operation::{self, AbsoluteOffset};

use crate::anim::{Tween, standard};
use crate::app::{App, Message};
use crate::settings::{SettingsMsg, motion};

use super::{Cmd, Entry, Hit, INPUT_ID, LIST_ID, LIST_PAD, MAX_LIST, rows, search, span_of, step};

const OPEN: Duration = Duration::from_millis(200);
const CLOSE: Duration = Duration::from_millis(110);

/// Palette events.
#[derive(Clone, Debug)]
pub(crate) enum PaletteMsg {
    Toggle,
    Close,
    Query(String),
    Hover(usize),
    Run(usize),
    Submit,
    Step(i32),
    Scroll(f32),
    Frame(Instant),
    Saved(advanced::Id),
    Refocus,
}

/// An open (or closing) palette.
#[derive(Clone, Debug)]
pub(crate) struct PaletteState {
    pub(crate) query: String,
    pub(crate) sel: usize,
    /// Animated highlight position and its target, in list content pixels.
    pub(crate) hl_y: f32,
    hl_to: f32,
    offset: f32,
    pub(crate) fade: Tween,
    closing: bool,
    prev_focus: Option<advanced::Id>,
    last_frame: Option<Instant>,
}

impl PaletteState {
    /// Whether a frame subscription is needed.
    pub(crate) fn animating(&self) -> bool {
        self.fade.active() || self.closing || (self.hl_y - self.hl_to).abs() > 0.3
    }
}

impl Cmd {
    pub(crate) fn message(self) -> Message {
        match self {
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
            Self::ProjectWizard => Message::Catalog(crate::projects::CatalogMsg::Wizard(
                crate::projects::wizard::WizardMsg::Open(crate::projects::wizard::Kind::Project),
            )),
            Self::SessionWizard => Message::Catalog(crate::projects::CatalogMsg::Wizard(
                crate::projects::wizard::WizardMsg::Open(crate::projects::wizard::Kind::Session),
            )),
            Self::SessionSettings(session) => Message::Catalog(
                crate::projects::CatalogMsg::Wizard(crate::projects::wizard::WizardMsg::Open(
                    crate::projects::wizard::Kind::Settings(session),
                )),
            ),
            Self::Setup => Message::Onboarding(crate::onboarding::OnbMsg::OpenChecklist),
            Self::AddMaster => Message::Connection(crate::connection::ConnMsg::AddOpen),
            Self::ConnectDevice => Message::Connection(crate::connection::ConnMsg::ConnectDevice),
        }
    }
}

impl App {
    /// Whether the palette is open and not closing.
    pub(crate) fn palette_open(&self) -> bool {
        self.palette.as_ref().is_some_and(|p| !p.closing)
    }

    /// The entries and the hits for the current query.
    pub(crate) fn palette_hits(&self) -> (Vec<Entry>, Vec<Hit>) {
        let entries = self.palette_entries();
        let query = self.palette.as_ref().map_or("", |p| p.query.as_str());
        let hits = search(&entries, query, &self.recent_cmds);
        (entries, hits)
    }

    /// Points the highlight at the selected row; returns the scroll task when it must move.
    fn palette_follow(&mut self, scroll: bool) -> Task<Message> {
        let (_, hits) = self.palette_hits();
        let (rows, total) = rows(&hits);
        let Some(p) = self.palette.as_mut() else {
            return Task::none();
        };
        p.sel = p.sel.min(hits.len().saturating_sub(1));
        let Some((top, bottom, y)) = span_of(&rows, p.sel) else {
            return Task::none();
        };
        p.hl_to = y;
        if !scroll {
            return Task::none();
        }
        let view = total.min(MAX_LIST);
        let pad = if p.sel + 1 == hits.len() {
            LIST_PAD
        } else {
            0.0
        };
        let off = super::reveal(p.offset, view, top, bottom + pad);
        if (off - p.offset).abs() < 0.5 {
            return Task::none();
        }
        p.offset = off;
        operation::scroll_to(
            LIST_ID,
            AbsoluteOffset {
                x: Some(0.0),
                y: Some(off),
            },
        )
    }

    fn palette_open_task(&mut self) -> Task<Message> {
        let reduce = self.settings.reduce_motion;
        if let Some(p) = self.palette.as_mut().filter(|p| p.closing) {
            p.closing = false;
            p.fade.retarget(1.0, motion(OPEN, reduce), standard);
            return operation::focus(INPUT_ID);
        }
        self.palette = Some(PaletteState {
            query: String::new(),
            sel: 0,
            hl_y: 0.0,
            hl_to: 0.0,
            offset: 0.0,
            fade: Tween::run(0.0, 1.0, motion(OPEN, reduce)),
            closing: false,
            prev_focus: None,
            last_frame: None,
        });
        // Positions the highlight; nothing to scroll yet.
        drop(self.palette_follow(false));
        if let Some(p) = self.palette.as_mut() {
            p.hl_y = p.hl_to;
        }
        advanced::operate(focusable::find_focused())
            .map(|id| Message::Palette(PaletteMsg::Saved(id)))
            .chain(operation::focus(INPUT_ID))
    }

    /// Starts the close animation and gives focus back to what had it.
    fn palette_close(&mut self, restore: bool) -> Task<Message> {
        let reduce = self.settings.reduce_motion;
        let Some(p) = self.palette.as_mut().filter(|p| !p.closing) else {
            return Task::none();
        };
        p.closing = true;
        p.fade.retarget(0.0, motion(CLOSE, reduce), standard);
        if !restore {
            return Task::none();
        }
        match p.prev_focus.clone() {
            Some(id) => operation::focus(id),
            None => advanced::operate(focusable::unfocus()),
        }
    }

    fn palette_run(&mut self, hit: usize) -> Task<Message> {
        let (entries, hits) = self.palette_hits();
        let Some(cmd) = hits
            .get(hit)
            .and_then(|h| entries.get(h.entry))
            .map(|e| e.cmd)
        else {
            return Task::none();
        };
        self.remember(cmd);
        let close = self.palette_close(!matches!(cmd, Cmd::FocusPane(_)));
        Task::batch([close, self.update(cmd.message())])
    }

    /// Handles a palette message.
    pub(crate) fn palette_update(&mut self, msg: PaletteMsg) -> Task<Message> {
        match msg {
            PaletteMsg::Toggle if self.palette_open() => self.palette_close(true),
            PaletteMsg::Toggle => self.palette_open_task(),
            PaletteMsg::Close => self.palette_close(true),
            PaletteMsg::Saved(id) => {
                if let Some(p) = self.palette.as_mut() {
                    p.prev_focus = Some(id);
                }
                Task::none()
            }
            PaletteMsg::Refocus => operation::focus(INPUT_ID),
            PaletteMsg::Query(q) => {
                let Some(p) = self.palette.as_mut().filter(|p| !p.closing) else {
                    return Task::none();
                };
                p.query = q;
                p.sel = 0;
                p.offset = 0.0;
                drop(self.palette_follow(false));
                operation::scroll_to(
                    LIST_ID,
                    AbsoluteOffset {
                        x: Some(0.0),
                        y: Some(0.0),
                    },
                )
            }
            PaletteMsg::Hover(i) => {
                if let Some(p) = self.palette.as_mut().filter(|p| !p.closing && p.sel != i) {
                    p.sel = i;
                    return self.palette_follow(false);
                }
                Task::none()
            }
            PaletteMsg::Step(d) => {
                let (_, hits) = self.palette_hits();
                if let Some(p) = self
                    .palette
                    .as_mut()
                    .filter(|p| !p.closing && !hits.is_empty())
                {
                    p.sel = step(p.sel, d, hits.len());
                    return self.palette_follow(true);
                }
                Task::none()
            }
            PaletteMsg::Submit => match self.palette.as_ref().filter(|p| !p.closing) {
                Some(p) => self.palette_run(p.sel),
                None => Task::none(),
            },
            PaletteMsg::Run(i) if self.palette_open() => self.palette_run(i),
            PaletteMsg::Run(_) => Task::none(),
            PaletteMsg::Scroll(y) => {
                if let Some(p) = self.palette.as_mut() {
                    p.offset = y;
                }
                Task::none()
            }
            PaletteMsg::Frame(now) => {
                self.palette_frame(now);
                Task::none()
            }
        }
    }

    fn palette_frame(&mut self, now: Instant) {
        let Some(p) = self.palette.as_mut() else {
            return;
        };
        let dt = p
            .last_frame
            .map_or(0.016, |l| now.saturating_duration_since(l).as_secs_f32())
            .min(0.05);
        p.last_frame = Some(now);
        let d = p.hl_to - p.hl_y;
        p.hl_y = if d.abs() < 0.3 {
            p.hl_to
        } else {
            p.hl_y + d * (1.0 - (-dt * 26.0).exp())
        };
        if p.closing && !p.fade.active() {
            self.palette = None;
        }
    }
}
