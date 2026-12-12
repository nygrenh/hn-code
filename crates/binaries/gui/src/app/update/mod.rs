//! The update function.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::{Duration, Instant};

use client_state::re_exports::SessionId;
use client_state::view::{ClientEvent, Q};
use iced::widget::{operation, scrollable, text_editor};
use iced::{Task, window};

use crate::connection::Routed;
use crate::conversation;
use crate::session_ui::follow_after;
use crate::settings::{self, SettingsMsg};

use super::{App, Message};

/// Length of the transcript fade on a session switch.
const SWITCH: Duration = Duration::from_millis(200);

impl App {
    /// Applies one message; layout and preference changes are saved.
    pub(crate) fn update(&mut self, message: Message) -> Task<Message> {
        let persist = matches!(
            message,
            Message::DropPane(..)
                | Message::MovePane(_)
                | Message::TogglePane(_)
                | Message::ResetLayout
                | Message::ApplyLayout(_)
                | Message::SaveLayout
                | Message::DeleteLayout(_)
                | Message::FocusPane(_)
                | Message::ToggleTheme
                | Message::ToggleSidebar
                | Message::Settings(
                    SettingsMsg::Theme(_)
                        | SettingsMsg::Accent(_)
                        | SettingsMsg::UiFont(_)
                        | SettingsMsg::CodeFont(_)
                        | SettingsMsg::Sidebar(_)
                        | SettingsMsg::Reduce(_)
                        | SettingsMsg::Toasts(_)
                        | SettingsMsg::DesktopNotify(_)
                        | SettingsMsg::Reset
                )
        );
        let focus = self.layers.focus_key();
        let frame = matches!(message, Message::Frame(_));
        self.queue_observe(&message);
        let task = self.update_inner(message);
        self.queue_sync();
        if !frame {
            self.onboarding_sync();
        }
        if persist {
            self.save();
        }
        if self.layers.focus_key() != focus {
            task.chain(self.restore_layer_focus())
        } else {
            task
        }
    }

    fn update_inner(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Noop => {}
            Message::CopyText(text) => return iced::clipboard::write(text),
            Message::DismissLayer => return self.dismiss_layer(),
            Message::FormCancel(owner) => return self.cancel_form(owner),
            Message::FormAction { owner, action } => {
                if self.layers.focus_key() == Some(owner) {
                    return self.update_inner(*action);
                }
            }
            Message::ClockTick => {
                return Task::perform(
                    async {
                        tokio::task::spawn_blocking(crate::connection::Clock::read)
                            .await
                            .ok()
                    },
                    |clock| clock.map_or(Message::Noop, Message::ClockChanged),
                );
            }
            Message::ClockChanged(clock) => {
                if self.clock.offset != clock.offset {
                    std::sync::Arc::make_mut(&mut self.model).label_sessions(clock.offset);
                }
                self.clock = clock;
            }
            Message::Key(event, status) => return self.key(event, status),
            Message::WindowOpened(id) => return self.opened_window(id),
            Message::WindowResized(id, size) => self.resized_window(id, size),
            Message::MonitorSize(id, size) => return self.initial_monitor(id, size),
            Message::CloseRequested(id) => {
                if self.connection.starting_local {
                    self.connection.close_after_start = Some(id);
                    return Task::none();
                }
                // Divider drags are only saved here.
                self.save();
                return self.shutdown().chain(window::close(id)).chain(iced::exit());
            }
            Message::Palette(m) => return self.palette_update(m),
            Message::Command(id) => return self.run_command(id),
            Message::PaneMenu => {
                let picks = crate::dock::Pane::ALL
                    .into_iter()
                    .map(|pane| {
                        let id = super::CommandId::FocusPane(pane);
                        let command = self.command(id);
                        super::layers::ChoiceEntry {
                            label: command.title,
                            state: match command.availability {
                                super::commands::Availability::Ready => {
                                    super::layers::ChoiceState::Enabled(id.press())
                                }
                                super::commands::Availability::Disabled(reason) => {
                                    super::layers::ChoiceState::Disabled(
                                        client_present::Wording::label(reason),
                                    )
                                }
                            },
                        }
                    })
                    .collect();
                return self.choices_update(super::layers::ChoiceMsg::Open(Box::new(
                    super::layers::Choices::new("Panes", picks, 0),
                )));
            }
            Message::Choices(message) => return self.choices_update(message),
            Message::Confirm(message) => return self.confirm_update(message),
            Message::Catalog(m) => return self.catalog_update(m),
            Message::Queue(m) => return self.queue_update(m),
            Message::Settings(m) => self.settings_update(m),
            Message::Profiles(m) => return self.profiles_update(m),
            Message::Onboarding(m) => return self.onboarding_update(m),
            Message::RuntimeStopped => {
                self.profile_runtime_stopped();
                self.device_name_runtime_stopped();
                self.device_runtime_stopped();
                self.wizard_runtime_stopped();
                self.live_update(Message::RuntimeStopped);
            }
            Message::Connection(m) => return self.connection_update(m),
            Message::Client(ClientEvent::Notify(n)) => return self.notification(&n),
            Message::Client(ClientEvent::Intent { .. })
                if matches!(self.link, super::Link::Down(super::LinkDown::Stopped)) => {}
            Message::Client(event) => {
                if self.profile_event(&event) {
                    return Task::none();
                }
                if let Some(task) = self.device_name_event(&event) {
                    return task;
                }
                self.catalog_event(&event);
                match self.connection_event(event) {
                    Routed::Handled(task) => return task,
                    Routed::Pass(event) => self.live_update(Message::Client(*event)),
                }
            }
            Message::Snapshot(model) => {
                let previous = std::sync::Arc::clone(&self.model);
                self.live_update(Message::Snapshot(model));
                self.refresh_masters();
                self.connection_snapshot();
                self.catalog_snapshot(&previous);
                self.edit_sync();
            }
            Message::DismissNotice(id) => self.notices.dismiss(id),
            Message::RetryNotice(id) => self.retry_notice(id),
            Message::Frame(now) => return self.frame(now),
            Message::ReplaceProfileKey(profile) => {
                self.profiles_open();
                let _ = self.refresh_offers(profile.master());
                return self.profiles_update(crate::profiles::ProfilesMsg::RekeyStart(
                    profile.master(),
                    *profile.id(),
                ));
            }
            Message::SelectSession(id) => {
                self.switch_to(id);
                self.open_active();
            }
            Message::ToggleProject(p) => {
                if !self.collapsed.remove(&p) {
                    self.collapsed.insert(p);
                }
            }
            Message::SearchChanged(s) => self.search = s,
            Message::Edit(action) => self.input.perform(action),
            Message::ChatScrolled(off, max) => {
                if !self.restore {
                    self.follow = follow_after(self.follow, self.scroll, off, max);
                    self.scroll = off;
                }
            }
            Message::JumpLatest => {
                self.follow = true;
                return operation::snap_to_end(conversation::LIST_ID);
            }
            Message::ToggleRow(key) => {
                if !self.toggled.remove(&key) {
                    self.toggled.insert(key);
                }
            }
            Message::ToggleSidebar => self.toggle_sidebar(),
            Message::ToggleTheme => self.toggle_theme(),
            Message::Approval(m) => self.approval_update(m),
            Message::Notify(m) => self.notify_update(m),
            Message::Started(..)
            | Message::RuntimeNotice(..)
            | Message::Send
            | Message::Stop
            | Message::RestoreDraft { .. }
            | Message::DiscardDraft { .. } => self.live_update(message),
            other => return self.pane_update(other),
        }
        Task::none()
    }

    fn frame(&mut self, now: Instant) -> Task<Message> {
        self.step_theme_fade(now);
        let Some(start) = self.switch_start else {
            return Task::none();
        };
        let len = settings::motion(SWITCH, self.settings.reduce_motion);
        let t = now.saturating_duration_since(start).as_secs_f32() / len.as_secs_f32().max(1e-3);
        self.switch_t = t.min(1.0);
        if t >= 1.0 {
            self.switch_start = None;
        }
        if !std::mem::take(&mut self.restore) {
            return Task::none();
        }
        if self.follow {
            operation::snap_to_end(conversation::LIST_ID)
        } else {
            let to = scrollable::AbsoluteOffset {
                x: 0.0,
                y: self.scroll,
            };
            operation::scroll_to(conversation::LIST_ID, to)
        }
    }

    /// Saves the outgoing session's draft and scroll, then shows `id` with a fade.
    pub(crate) fn switch_to(&mut self, id: Q<SessionId>) {
        if self.active == Some(id) {
            return;
        }
        if let Some(old) = self.active {
            let draft = self.input.text().trim_end_matches('\n').to_owned();
            self.session_ui
                .entry(old)
                .or_default()
                .save(draft, self.scroll, self.follow);
        }
        self.active = Some(id);
        let ui = self.session_ui.get(&id).cloned().unwrap_or_default();
        self.input = text_editor::Content::with_text(&ui.draft);
        self.input
            .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        self.scroll = ui.scroll;
        self.follow = ui.follow;
        self.restore = true;
        self.switch_start = Some(Instant::now());
        self.switch_t = 0.0;
    }
}
