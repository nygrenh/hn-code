//! Typed failures while opening or saving a queue message.
use crate::prelude::*;

use std::sync::Arc;

use client_state::view::IntentFailure;

#[derive(Debug)]
pub(crate) enum EditProblem {
    Read(IntentFailure),
    Save(IntentFailure),
    SubmitRead(Arc<Error>),
    SubmitSave(Arc<Error>),
    InvalidContent(client_state::Error),
    NoConnection,
    EditorClosed,
    ItemMismatch,
    MissingMessage,
    UnexpectedReply,
}

impl EditProblem {
    pub(crate) fn text(&self) -> String {
        match self {
            Self::Read(failure) => format!(
                "The message could not be read. {}",
                crate::errors::human_failure(failure)
            ),
            Self::Save(failure) => format!(
                "The edit could not be saved. {}",
                crate::errors::human_failure(failure)
            ),
            Self::SubmitRead(error) => format!("The message could not be read. {error}"),
            Self::SubmitSave(error) => format!("The edit was not sent. {error}"),
            Self::InvalidContent(error) => format!("The message could not be read. {error}"),
            Self::NoConnection => "Connect to the master to read the message".into(),
            Self::EditorClosed => "The editor is closed".into(),
            Self::ItemMismatch => "The master returned another queue item".into(),
            Self::MissingMessage => "The queue item has no message".into(),
            Self::UnexpectedReply => "The master sent an unexpected reply".into(),
        }
    }
}
