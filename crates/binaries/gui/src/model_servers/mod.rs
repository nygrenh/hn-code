//! One model server: how many requests it gets, who goes next and how long it may take.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ServerAddress};
use client_state::view::{
    IntentFailure, IntentId, ModelServerSettings, ModelServerView, QueueOrder,
};

use crate::app::LayerId;
use crate::form::{FieldIssue, Validate};

pub(crate) use view::view;

mod update;
mod view;

#[derive(Clone, Debug)]
pub(crate) enum ServerMsg {
    /// Opens the form over the profile list that shows the server.
    Open(LayerId, MasterId, ServerAddress),
    /// Digits; blank sets no limit.
    Requests(String),
    Order(QueueOrder),
    /// Digits, in seconds.
    FirstToken(String),
    Save,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ServerField {
    Requests,
    FirstToken,
}

/// A number that a field does not take.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NotANumber;

/// The settings as typed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ServerValues {
    pub(crate) requests: String,
    pub(crate) order: QueueOrder,
    pub(crate) first_token: String,
}

/// The form of one server on its mounted layer.
#[derive(Debug)]
pub(crate) struct ServerForm {
    pub(crate) master: MasterId,
    pub(crate) address: ServerAddress,
    pub(crate) values: ServerValues,
    /// The values as the master listed them.
    listed: ServerValues,
    /// The save in flight.
    pub(crate) saving: Option<IntentId>,
    pub(crate) failure: Option<IntentFailure>,
    /// A save was refused by a field, so fields show their problems.
    pub(crate) checked: bool,
}

impl From<ModelServerSettings> for ServerValues {
    fn from(settings: ModelServerSettings) -> Self {
        Self {
            requests: settings
                .requests_at_once
                .map(|requests| requests.to_string())
                .unwrap_or_default(),
            order: settings.order,
            first_token: settings.first_token_secs.to_string(),
        }
    }
}

impl ServerValues {
    fn requests(&self) -> Result<Option<u16>, NotANumber> {
        match self.requests.trim() {
            "" => Ok(None),
            typed => positive(typed).map(Some),
        }
    }

    fn first_token(&self) -> Result<u32, NotANumber> {
        positive(self.first_token.trim())
    }

    fn settings(&self) -> Result<ModelServerSettings, NotANumber> {
        Ok(ModelServerSettings {
            requests_at_once: self.requests()?,
            order: self.order,
            first_token_secs: self.first_token()?,
        })
    }
}

impl Validate for ServerValues {
    type Field = ServerField;
    type Issue = NotANumber;

    fn validate(&self) -> Vec<FieldIssue<ServerField, NotANumber>> {
        let requests = self.requests().err();
        let first_token = self.first_token().err();
        [
            (ServerField::Requests, requests),
            (ServerField::FirstToken, first_token),
        ]
        .into_iter()
        .filter_map(|(field, issue)| issue.map(|issue| FieldIssue { field, issue }))
        .collect()
    }
}

impl ServerForm {
    pub(crate) fn new(master: MasterId, server: ModelServerView) -> Self {
        let values = ServerValues::from(server.settings);
        Self {
            master,
            address: server.address,
            listed: values.clone(),
            values,
            saving: None,
            failure: None,
            checked: false,
        }
    }

    pub(crate) fn dirty(&self) -> bool {
        self.values != self.listed
    }

    pub(crate) const fn busy(&self) -> bool {
        self.saving.is_some()
    }
}

fn positive<T: std::str::FromStr + Default + PartialEq>(typed: &str) -> Result<T, NotANumber> {
    typed
        .parse()
        .ok()
        .filter(|number| *number != T::default())
        .ok_or(NotANumber)
}
