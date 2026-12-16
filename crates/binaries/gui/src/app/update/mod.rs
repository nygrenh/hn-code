//! The update function.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Motion;

use std::time::{Duration, Instant};

use client_state::re_exports::SessionId;
use client_state::view::{ClientEvent, Q};
use iced::widget::{operation, scrollable, text_editor};
use iced::{Task, window};

use crate::connection::{ConnMsg, Routed};
use crate::conversation;
use crate::session_ui::follow_after;
use crate::settings::{self, SettingsMsg};

use super::{App, Message};

impl App {
    /// Applies one message; layout and preference changes are saved.
    pub(crate) fn update(&mut self, message: Message) -> Task<Message> {
        let close_navigation = self.layers.close_consent().is_some()
            && matches!(
                &message,
                Message::Key(iced::keyboard::Event::KeyPressed { key, .. }, _)
                    if matches!(
                        key.as_ref(),
                        iced::keyboard::Key::Named(
                            iced::keyboard::key::Named::Escape | iced::keyboard::key::Named::Tab
                        )
                    )
            );
        let terminal_connection = matches!(
            &message,
            Message::Client(ClientEvent::Connection { phase, .. }) if phase.is_terminal()
        );
        if self.close.frozen
            && !terminal_connection
            && !close_navigation
            && !matches!(
                &message,
                Message::CloseRequested(_)
                    | Message::CloseBarrier { .. }
                    | Message::CloseSaved { .. }
                    | Message::CloseProducerTimeout { .. }
                    | Message::CloseShutdownFinished { .. }
                    | Message::CloseConsent { .. }
                    | Message::Snapshot(_)
                    | Message::RuntimeStopped
                    | Message::Started(_)
                    | Message::UiStateSaved(_)
                    | Message::Client(
                        ClientEvent::Intent { .. }
                            | ClientEvent::Paired { .. }
                            | ClientEvent::PairingFailed { .. }
                    )
                    | Message::Connection(
                        ConnMsg::Added(..)
                            | ConnMsg::AutoConnectSaved(..)
                            | ConnMsg::Removed(..)
                            | ConnMsg::LocalStarted(..)
                            | ConnMsg::LocalDone(..)
                            | ConnMsg::Autostarted(..)
                            | ConnMsg::LogOpened(..)
                            | ConnMsg::CredentialSaved(..)
                            | ConnMsg::CredentialSaveFailed(..)
                    )
            )
        {
            return Task::none();
        }
        if self.close.frozen
            && let Message::Snapshot(model) = &message
        {
            self.close.deferred_snapshot = Some(std::sync::Arc::clone(model));
            return Task::none();
        }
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
                | Message::SelectSession(_)
                | Message::Catalog(
                    crate::projects::CatalogMsg::PickMode(..)
                        | crate::projects::CatalogMsg::PickProfile(..),
                )
                | Message::ToggleProject(_)
                | Message::Activate(_)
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
        self.logo.watch.message(&message, std::time::Instant::now());
        if matches!(message, Message::Key(..)) {
            self.logo_touch();
        }
        let task = self.update_inner(message);
        if !self.close.frozen {
            self.queue_sync();
        }
        let pair = if !frame && !self.close.frozen {
            self.setup_sync();
            self.setup_autopair()
        } else {
            Task::none()
        };
        let task = Task::batch([task, pair]);
        let task = if frame || self.close.frozen {
            task
        } else {
            Task::batch([task, self.logo_sync()])
        };
        let task = if persist {
            Task::batch([task, self.save()])
        } else {
            task
        };
        if self.layers.focus_key() != focus {
            task.chain(self.restore_layer_focus())
        } else {
            task
        }
    }

    fn update_inner(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Noop => {}
            Message::Logo(message) => return self.logo_update(message),
            Message::UiStateSaved(result) => return self.ui_state_saved(result),
            Message::CopyText(text) => return iced::clipboard::write(text),
            Message::OpenLink(url) => return crate::conversation::link::open(url),
            Message::LinkOpened(result) => {
                if let Err(error) = result {
                    self.local_notice(super::LocalOperation::OpenLink, error, None);
                }
            }
            Message::CopyRecovered(id) => {
                if let Some(message) = self.recovered_message(id) {
                    return iced::clipboard::write(message.text.clone());
                }
            }
            Message::RestoreRecovered(id) => self.restore_recovered(id),
            Message::DiscardRecovered(id) => {
                self.ask_destructive(super::layers::Destructive::Recovered(id));
            }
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
            Message::CloseRequested(id) => return self.close_requested(id),
            Message::CloseBarrier {
                window,
                attempt,
                deadline,
                receipts_checked,
                result,
            } => {
                return self.close_barrier(window, attempt, deadline, receipts_checked, result);
            }
            Message::CloseSaved {
                window,
                attempt,
                result,
            } => {
                return self.close_saved(window, attempt, result);
            }
            Message::CloseProducerTimeout { window, attempt } => {
                return self.close_producer_timeout(window, attempt);
            }
            Message::CloseShutdownFinished {
                window,
                attempt,
                result,
            } => {
                return self.close_shutdown_finished(window, attempt, result);
            }
            Message::CloseConsent {
                window,
                attempt,
                consent,
                proceed,
            } => {
                return self.close_consent(window, attempt, consent, proceed);
            }
            Message::Palette(m) => return self.palette_update(m),
            Message::Command(id) => return self.run_command(id),
            Message::PaneMenu => {
                let picked = self.pane_picked();
                return self.choices_update(super::layers::ChoiceMsg::Open(Box::new(
                    super::layers::Choices::new("Panes", self.pane_choices(), picked)
                        .dropdown(picked),
                )));
            }
            Message::Choices(message) => return self.choices_update(message),
            Message::Confirm(message) => return self.confirm_update(message),
            Message::Catalog(m) => return self.catalog_update(m),
            Message::Queue(m) => return self.queue_update(m),
            Message::Settings(m) => self.settings_update(m),
            Message::Profiles(m) => return self.profiles_update(m),
            Message::Setup(m) => return self.setup_update(m),
            Message::NewSession(m) => return self.new_session_update(m),
            Message::Folder(m) => return self.folder_update(m),
            Message::Defaults(m) => return self.defaults_update(m),
            Message::RuntimeStopped => {
                self.profile_runtime_stopped();
                self.device_name_runtime_stopped();
                self.device_runtime_stopped();
                self.wizard_runtime_stopped();
                self.launch_runtime_stopped();
                self.live_update(Message::RuntimeStopped);
                return self.connection_producers_settled();
            }
            Message::Connection(m) => {
                let task = self.connection_update(m);
                return task.chain(self.connection_producers_settled());
            }
            Message::Client(ClientEvent::Notify(n)) => return self.notification(&n),
            Message::Client(ClientEvent::Intent { .. })
                if matches!(self.link, super::Link::Down(super::LinkDown::Stopped)) => {}
            Message::Client(event) => {
                if self.profile_event(&event) {
                    return self.connection_producers_settled();
                }
                if let Some(task) = self.device_name_event(&event) {
                    return task.chain(self.connection_producers_settled());
                }
                self.catalog_event(&event);
                match self.connection_event(event) {
                    Routed::Handled(task) => {
                        return task.chain(self.connection_producers_settled());
                    }
                    Routed::Pass(event) => {
                        self.live_update(Message::Client(*event));
                    }
                }
                return self.connection_producers_settled();
            }
            Message::Snapshot(model) => {
                let previous = std::sync::Arc::clone(&self.model);
                self.live_update(Message::Snapshot(model));
                self.refresh_masters();
                self.connection_snapshot();
                self.catalog_snapshot(&previous);
                self.edit_sync();
                return self.follow_output();
            }
            Message::Started(result) => {
                self.live_update(Message::Started(result));
                let autostart = self.autostart_local_master();
                return Task::batch([autostart, self.connection_producers_settled()]);
            }
            Message::DismissNotice(id) => self.notices.dismiss(id),
            Message::Undo(token) => {
                let matched = self.undo.as_ref().is_some_and(|undo| undo.token == token);
                self.run_undo(token);
                if matched {
                    return self.save();
                }
            }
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
                self.refresh_permissions();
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
                // Following would snap away from the row the person just opened.
                self.follow = false;
            }
            Message::ToggleSidebar => self.toggle_sidebar(),
            Message::ToggleTheme => self.toggle_theme(),
            Message::Approval(m) => self.approval_update(m),
            Message::Notify(m) => self.notify_update(m),
            Message::RuntimeNotice(..)
            | Message::Send
            | Message::Stop
            | Message::RestoreDraft { .. }
            | Message::DiscardDraft { .. } => self.live_update(message),
            other => return self.pane_update(other),
        }
        Task::none()
    }

    /// Keeps the transcript at its end while the user is there.
    fn follow_output(&self) -> Task<Message> {
        // A pending restore positions the list itself.
        if self.follow && !self.restore && self.active.is_some() {
            operation::snap_to_end(conversation::LIST_ID)
        } else {
            Task::none()
        }
    }

    fn frame(&mut self, now: Instant) -> Task<Message> {
        self.undo_expire(now);
        self.step_theme_fade(now);
        let Some(start) = self.switch_start else {
            return Task::none();
        };
        let len = settings::motion(Motion::Base.duration(), self.settings.reduce_motion);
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
        self.restored_active = None;
        if self.active == Some(id) {
            return;
        }
        if let Some(old) = self.active {
            let draft = self.input.text();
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
