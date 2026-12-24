//! One project write of Python code, which is a governed `write` call.
use crate::prelude::*;

use agent::{MAX_TOOL_ARGS_BYTES, SubCallOutcome, SubCallStatus};
use frame_protocol::{FileData, FileFailure, FileValue, RaisedKind};

use super::{super::Settled, text};
use crate::{
    effects::{CallKind, Intent},
    run::{
        calls::{Ready, settle},
        data::raise,
    },
    value::Body,
};

/// The tool that changes a project file.
pub(super) const NAME: &str = "write";
/// Marks the calls made for file requests; the helper's own numbers are below it.
const FILE_CALL: u64 = 1 << 63;
/// Room for what the tool adds to its arguments.
const ADDED_ARGS_BYTES: usize = 1024;

/// Whether `call_id` belongs to a file request.
pub(in crate::run) const fn is_file_call(call_id: u64) -> bool {
    call_id & FILE_CALL != 0
}

/// Drops the tool names that errors of a call begin with.
pub(super) fn reason(mut message: &str) -> &str {
    while let Some(rest) = ["write failed: ", "write did not run: ", "write: "]
        .iter()
        .find_map(|lead| message.strip_prefix(lead))
    {
        message = rest;
    }
    message
}

/// A project write the script waits for.
#[derive(Clone, Debug)]
pub(in crate::run) struct Writing {
    request_id: u64,
    /// Relative to the project.
    path: String,
    /// What Python reports as written: characters of text, or bytes.
    count: u64,
}

impl Writing {
    pub(super) fn new(request_id: u64, path: String, data: &FileData) -> Self {
        let count = match data {
            FileData::Text(text) => text.chars().count(),
            FileData::Bytes(bytes) => bytes.len(),
        };
        Self {
            request_id,
            path,
            count: count as u64,
        }
    }

    pub(super) fn path(&self) -> &str {
        &self.path
    }

    pub(super) const fn request_id(&self) -> u64 {
        self.request_id
    }

    pub(super) const fn value(&self) -> FileValue {
        FileValue::Written(self.count)
    }

    pub(in crate::run) const fn call_id(&self) -> u64 {
        FILE_CALL | self.request_id
    }

    /// Returns the call that writes `data`.
    pub(super) fn intent(&self, data: FileData, range: SourceRange) -> Result<Intent, FileFailure> {
        let content = match data {
            FileData::Text(text) => text,
            FileData::Bytes(bytes) => {
                String::from_utf8(bytes).map_err(|_binary| text::binary(&self.path))?
            }
        };
        let args = serde_json::json!({ "path": self.path, "content": content }).to_string();
        if args.len() > MAX_TOOL_ARGS_BYTES - ADDED_ARGS_BYTES {
            return Err(text::encoded_too_large(&self.path));
        }
        Ok(Intent {
            call_id: self.call_id(),
            name: NAME.to_owned(),
            args,
            // The script is suspended until the write ends, which is what awaiting it means.
            site: CallSite::Awaited,
            range,
            kind: CallKind::Effect,
        })
    }

    /// Says that nothing was written.
    pub(in crate::run) fn dropped(&self, reason: &str) -> String {
        let reason = reason.trim_end_matches('.');
        format!("'{}' was not written: {reason}.", self.path)
    }

    /// Says that the end of the write is not known.
    pub(in crate::run) fn uncertain(&self) -> String {
        format!(
            "'{}' may not have been written: the script ended first.",
            self.path
        )
    }

    /// Says that the write did not happen, or may not have, after the child ended so.
    pub(in crate::run) fn cut(&self, outcome: &SubCallOutcome) -> Option<String> {
        match outcome.status() {
            SubCallStatus::Ok => None,
            SubCallStatus::Denied => Some(self.dropped("the user denied it")),
            SubCallStatus::ApprovalTimedOut => Some(self.dropped("nobody approved it in time")),
            SubCallStatus::NotPermitted => Some(self.dropped("this mode does not permit it")),
            SubCallStatus::TimedOut | SubCallStatus::Cancelled | SubCallStatus::Interrupted => {
                Some(self.uncertain())
            }
            SubCallStatus::Error
            | SubCallStatus::WorkspaceBusy
            | SubCallStatus::ResourceBusy
            | SubCallStatus::EnvironmentChanged => Some(self.dropped(outcome.diagnostic())),
        }
    }

    /// Says that the write did not happen, for an answer the script did not get any more.
    pub(in crate::run) fn failed(&self, ready: &Ready) -> Option<String> {
        let error = ready.result.result.as_ref().err()?;
        Some(self.dropped(reason(&error.message)))
    }

    /// Maps the end of the child. Its result is not loaded: Python gets only a number.
    pub(in crate::run) fn settled(
        &self,
        tool: &ToolDescriptor,
        outcome: &SubCallOutcome,
    ) -> Settled {
        let body = Ok(Body::default());
        let mut settled = settle(self.call_id(), tool, &self.path, outcome, body);
        if let Ok(ready) = &mut settled {
            ready.cut = None;
            // The answer to the script records its own.
            ready.failure = None;
            ready.result.result = match (outcome.status(), outcome.diagnostic()) {
                (SubCallStatus::Ok, _) => Ok(Value::None),
                (_, "") => Err(raise(RaisedKind::Runtime, "the write failed")),
                (_, text) => Err(raise(RaisedKind::Runtime, text)),
            };
        }
        Settled {
            write: Some(self.cut(outcome)),
            result: settled,
        }
    }
}
