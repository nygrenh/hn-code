//! Starting a master on this computer, followed by the normal pairing flow.
use crate::prelude::*;

use std::sync::Arc;
use std::time::Duration;

use iced::Task;

use super::status::{Operation, Status};
use crate::app::{App, Link, Message};

use super::{ConnMsg, ConnectMode, LOCAL_LABEL, SecretText, connect::unavailable};
use crate::form::Validate;

const START_TIMEOUT: Duration = Duration::from_secs(15);

impl App {
    /// The connect form's primary action: start here or pair with a link.
    pub(super) fn connect_go(&mut self) -> Task<Message> {
        let c = &mut self.connection;
        let owner = self.layers.add_draft_id();
        let Some(add) = self.layers.add_draft_mut() else {
            return Task::none();
        };
        if unavailable(c, add, true).is_some() {
            return Task::none();
        }
        c.connect_feedback_owner = owner;
        c.status = None;
        if let Some(issue) = add.validate().first() {
            add.attempted = true;
            return iced::widget::operation::focus(issue.field.id());
        }
        match add.values().mode {
            ConnectMode::Local => self.start_local_master(),
            ConnectMode::Remote => self.submit_invite(),
        }
    }

    /// Starts or reuses the master of this computer and pairs with it, through the connect form.
    pub(crate) fn pair_local_here(&mut self) -> Task<Message> {
        self.setup.starting_here = true;
        self.layers
            .set_connect_form(Some(super::AddForm::new(ConnectMode::Local)));
        self.connect_go()
    }

    pub(super) fn start_local_master(&mut self) -> Task<Message> {
        let c = &mut self.connection;
        if c.starting_local || c.pairing.is_some() {
            return Task::none();
        }
        if !matches!(self.link, Link::Live(_)) {
            c.feedback(Status::Starting);
            return Task::none();
        }
        let Some(dir) = c.local_data_dir.clone() else {
            c.feedback(Status::MissingDirectory);
            return Task::none();
        };
        c.starting_local = true;
        c.local_form = self.layers.add_draft_id();
        c.feedback(Status::ProcessProgress(super::LocalAction::Start));
        Task::perform(
            async move {
                // The helper owns its startup deadline and reaps a failed child.
                // Keep the blocking join until bounded cleanup finishes.
                tokio::task::spawn_blocking(move || {
                    process_base::start_background_master(&dir, START_TIMEOUT)
                        .map(SecretText::new)
                        .map_err(|error| {
                            Arc::new(gui_err!(LocalState, "local master startup failed", error))
                        })
                })
                .await
                .unwrap_or_else(|error| {
                    Err(Arc::new(gui_err!(
                        LocalState,
                        "local master startup task stopped",
                        error
                    )))
                })
            },
            |result| Message::Connection(ConnMsg::LocalStarted(result)),
        )
    }

    pub(crate) fn local_master_started(
        &mut self,
        result: Result<SecretText, Arc<Error>>,
    ) -> Task<Message> {
        if !self.connection.starting_local {
            return Task::none();
        }
        self.connection.starting_local = false;
        if self.close_in_progress() {
            self.defer_local_start(result);
            return Task::none();
        }
        let form = self.connection.local_form.take();
        match result {
            Ok(uri) => {
                if form.is_none() || form != self.layers.add_draft_id() {
                    self.connection.feedback(Status::MasterStarted);
                    return Task::none();
                }
                let Some(add) = self.layers.add_draft_mut() else {
                    self.connection.feedback(Status::MasterStarted);
                    return Task::none();
                };
                let values = add.values_mut();
                values.uri = uri;
                if values.label.trim().is_empty() {
                    values.label = LOCAL_LABEL.into();
                }
                self.submit_invite()
            }
            Err(reason) => {
                tracing::warn!(%reason, "local startup failed");
                let dir = self.connection.local_data_dir.clone();
                let mut status = Status::start_failure(Operation::Start, reason, dir.as_deref());
                if let Status::LocalFailure { logs, .. } = &mut status {
                    *logs = dir.map(|directory| directory.join("logs"));
                }
                self.connection.feedback(status);
                Task::none()
            }
        }
    }
}
