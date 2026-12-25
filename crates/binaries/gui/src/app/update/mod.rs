//! The update function.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::{Duration, Instant};

use client_state::re_exports::SessionId;
use client_state::view::{ClientEvent, Q};
use iced::widget::{operation, text_editor};
use iced::{Task, window};

use crate::connection::{ConnMsg, Routed};
use crate::dock::Pane;

use super::{App, Event, LocalOperation, Message};

impl App {
    /// Applies one message, then saves whatever persisted state it changed.
    pub(crate) fn update(&mut self, message: Message) -> Task<Message> {
        // Timing changes no state the reconcilers below watch.
        let message = match message {
            Message::Perf(message) => {
                let task = self.absorb_perf(message, Instant::now());
                return Task::batch([task, self.feedback_sync()]);
            }
            message => message,
        };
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
                    | Message::EventsMissed
                    | Message::RuntimeStopped
                    | Message::Started(_)
                    | Message::UiStateSaved(_)
                    | Message::Feedback(super::FeedbackMsg::Expired(_))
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
        let focus = self.layers.focus_key();
        let frame = matches!(message, Message::Frame(_));
        self.queue_observe(&message);
        self.logo.watch.message(&message, std::time::Instant::now());
        if matches!(message, Message::Key(..)) {
            self.logo_touch();
        }
        let exact = match &message {
            Message::Client(ClientEvent::Intent { id, status, .. }) => {
                self.files_observe(*id, status);
                Task::batch([
                    self.exact_observe(*id, status),
                    self.source_observe(*id, status),
                    self.summary_observe(*id, status),
                ])
            }
            Message::EventsMissed => self.reads_missed(),
            _ => Task::none(),
        };
        let task = self.update_inner(message);
        let task = Task::batch([exact, task, self.feedback_sync()]);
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
            Task::batch([task, self.logo_sync(), self.files_lay()])
        };
        // The close protocol writes its own checkpoint.
        let task = if self.close.frozen {
            task
        } else {
            Task::batch([task, self.save_changes()])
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
            Message::CopyText(text) => return iced::clipboard::write(text.to_string()),
            Message::OpenLink(url) => return crate::conversation::link::open(url),
            Message::LinkOpened(result) => {
                if let Err(error) = result {
                    self.report(Event::local(LocalOperation::OpenLink, error));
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
            Message::Choice(m) => self.choice_update(m),
            Message::Queue(m) => return self.queue_update(m),
            Message::Settings(m) => self.settings_update(m),
            Message::Profiles(m) => return self.profiles_update(m),
            Message::Setup(m) => return self.setup_update(m),
            Message::NewSession(m) => return self.new_session_update(m),
            Message::Folder(m) => return self.folder_update(m),
            Message::Defaults(m) => return self.defaults_update(m),
            Message::ModelServer(m) => return self.model_server_update(m),
            Message::Environment(m) => return self.environment_update(m),
            Message::Files(m) => return self.files_update(m),
            Message::RuntimeStopped => {
                self.profile_runtime_stopped();
                self.device_name_runtime_stopped();
                self.device_runtime_stopped();
                self.wizard_runtime_stopped();
                self.launch_runtime_stopped();
                self.model_server_runtime_stopped();
                self.environment_runtime_stopped();
                self.files_missed();
                self.live_update(Message::RuntimeStopped);
                return self.connection_producers_settled();
            }
            Message::Connection(m) => {
                let task = self.connection_update(m);
                return task.chain(self.connection_producers_settled());
            }
            Message::Client(ClientEvent::Notify(n)) => self.report(Event::Attention(n)),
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
            Message::EventsMissed => self.approvals_sync(),
            Message::Snapshot(model) => {
                crate::perf::count(|c| c.snapshots_applied += 1);
                let previous = std::sync::Arc::clone(&self.model);
                self.live_update(Message::Snapshot(model));
                self.refresh_masters();
                self.scratch_root_sync(&previous);
                self.connection_snapshot();
                self.catalog_snapshot(&previous);
                self.environment_snapshot();
                self.files_snapshot();
                self.edit_sync();
                self.approvals_sync();
                self.plans.sync(&self.model);
                self.summaries_sync();
                self.choice_sync(&previous);
                self.scroll.stick();
            }
            Message::Started(result) => {
                self.live_update(Message::Started(result));
                let autostart = self.autostart_local_master();
                return Task::batch([autostart, self.connection_producers_settled()]);
            }
            Message::Undo(token) => self.run_undo(token),
            Message::Frame(now) => self.appearance.step(now),
            Message::ReplaceProfileKey(profile) => {
                self.profiles_open();
                let _ = self.refresh_offers(profile.master());
                return self.profiles_update(crate::profiles::ProfilesMsg::RekeyStart(
                    profile.master(),
                    *profile.id(),
                ));
            }
            Message::SelectSession(id) => {
                self.context_open = false;
                self.switch_to(id);
                self.refresh_permissions();
                self.open_active();
                self.approvals_sync();
                self.summaries_sync();
                self.choice_follow();
            }
            Message::ToggleProject(p) => {
                if !self.collapsed.remove(&p) {
                    self.collapsed.insert(p);
                }
            }
            Message::SearchChanged(s) => self.search = s,
            Message::Edit(action) => {
                if action.is_edit() {
                    self.send_failure = None;
                }
                self.input.perform(action);
            }
            // The widgets already hold the new position; this only rebuilds the view.
            Message::ChatScrolled => {}
            Message::JumpLatest => self.scroll.jump_to_end(),
            Message::ToggleRow(key) => {
                if !self.toggled.remove(&key) {
                    self.toggled.insert(key);
                }
                self.script_toggled(key);
                self.summaries_sync();
                // Following keeps the end in view; otherwise layout holds the view still.
                self.scroll.stick();
            }
            Message::ToggleSidebar => self.toggle_sidebar(),
            Message::ToggleTheme => self.appearance.toggle_theme(Instant::now()),
            Message::Approval(m) => return self.approval_update(m),
            Message::Plan(m) => return self.plan_update(m),
            Message::Summary(m) => return self.summary_update(m),
            Message::ContextDetails(open) => self.context_open = open,
            Message::Script(m) => self.script_update(m),
            Message::Feedback(m) => self.feedback_update(m),
            Message::Report(..)
            | Message::Send
            | Message::Stop
            | Message::RestoreDraft { .. }
            | Message::DiscardDraft { .. } => self.live_update(message),
            other => return self.pane_update(other),
        }
        Task::none()
    }

    /// Saves the outgoing session's draft and scroll, then shows `id` with a fade.
    pub(crate) fn switch_to(&mut self, id: Q<SessionId>) {
        self.restored_active = None;
        if self.active == Some(id) {
            return;
        }
        if let Some(old) = self.active {
            let draft = self.input.text();
            let scroll = std::mem::take(&mut self.scroll);
            self.session_ui.entry(old).or_default().save(draft, scroll);
        }
        self.active = Some(id);
        let ui = self.session_ui.entry(id).or_default();
        self.input = text_editor::Content::with_text(&ui.draft);
        self.scroll = std::mem::take(&mut ui.scroll);
        self.input
            .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        self.switch_start = Some(Instant::now());
    }
}
