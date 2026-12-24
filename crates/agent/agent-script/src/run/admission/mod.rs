//! How announced calls become governed children.
use crate::prelude::*;

use agent::{CorrelationKey, SourceSpan, SubCallRequest, SubCallTicket, ToolArgs, ToolName};
use frame_protocol::{CallResult, RaisedKind};
use futures_util::FutureExt;
use tokio::io::{AsyncRead, AsyncWrite};

use super::{
    Run, Settled, Stop, Submission, broken,
    calls::{self, Ready, settle},
    data,
    failures::{Failure, subject},
    files::{ENDED, Filing, is_file_call},
    lost,
};
use crate::effects::Intent;

impl<'a, R, W> Run<'a, R, W>
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    pub(super) fn call(
        &mut self,
        call_id: u64,
        name: String,
        args: Vec<u8>,
        site: CallSite,
        range: SourceRange,
    ) -> Result<(), Stop> {
        let tool = self
            .context
            .callables()
            .get(&name)
            .filter(|_| self.catalog.contains(&name))
            .filter(|_| !is_file_call(call_id))
            .ok_or_else(broken)?;
        range
            .validate_source(self.context.source().as_str())
            .map_err(|error| lost(&script_err!(Protocol, "a call range is invalid", error)))?;
        let args = String::from_utf8(args)
            .map_err(|error| lost(&script_err!(Protocol, "arguments are not text", error)))?;
        let kind = calls::kind(tool);
        let intent = Intent {
            call_id,
            name,
            args,
            site,
            range,
            kind,
        };
        if let Err(intent) = self.intents.offer(intent) {
            self.reject(&intent, "too many calls pending, await in smaller batches");
        }
        Ok(())
    }

    /// Answers a call that never became a child with a catchable exception.
    fn reject(&mut self, intent: &Intent, message: &str) {
        let call_id = intent.call_id;
        self.commands.remove(&call_id);
        let result = Err(data::raise(RaisedKind::Runtime, message));
        self.ready.insert(
            call_id,
            Ready {
                kept: None,
                result: CallResult { call_id, result },
                bytes: message.len(),
                child: false,
                cut: None,
                failure: Some(Failure::new(&intent.name, &subject(intent), message)),
                kind: intent.kind,
            },
        );
    }

    pub(super) fn submission(&self, intent: Intent) -> Submission<'a> {
        let port = self.children.port();
        async move {
            let request = ToolName::try_new(intent.name.as_str()).and_then(|name| {
                Ok(SubCallRequest::new(
                    name,
                    ToolArgs::try_new(intent.args.as_str())?,
                    SourceSpan::try_new(intent.range.start, intent.range.end).ok(),
                    CorrelationKey::new(intent.call_id),
                ))
            });
            let admitted = match request {
                Ok(request) => port.submit(request).await,
                Err(error) => Err(error),
            };
            (intent, admitted)
        }
        .boxed()
    }

    pub(super) fn admitted(
        &mut self,
        intent: &Intent,
        admitted: Result<SubCallTicket, agent::Error>,
    ) -> Result<(), Stop> {
        let writing = match &self.filing {
            Some(Filing::Write(writing)) if writing.call_id() == intent.call_id => {
                Some(writing.clone())
            }
            _ => None,
        };
        let never_written = || writing.as_ref().map(|writing| writing.dropped(ENDED));
        let ticket = match admitted {
            Ok(ticket) => ticket,
            Err(error) if error.kind() == agent::ErrorKind::InvalidRequest => {
                let message = format!("{}: {}", intent.name, error.message());
                self.reject(intent, &message);
                return Ok(());
            }
            Err(error) if error.kind() == agent::ErrorKind::Cancelled => {
                self.unwritten = never_written();
                return Err(Stop::Cancelled);
            }
            Err(error) => {
                self.unwritten = never_written();
                return Err(Stop::Failed(format!(
                    "{} could not start: {}",
                    intent.name,
                    error.message()
                )));
            }
        };
        self.children.admit(intent.kind);
        let tool = self
            .context
            .callables()
            .get(&intent.name)
            .ok_or_else(broken)?;
        let reads = self.context.reads();
        let call_id = intent.call_id;
        if let Some(writing) = writing {
            self.open
                .push(async move { writing.settled(tool, &ticket.outcome().await) }.boxed());
            return Ok(());
        }
        let subject = subject(intent);
        self.open.push(
            async move {
                let outcome = ticket.outcome().await;
                let body = data::body(reads, tool, &outcome).await;
                Settled {
                    write: None,
                    result: settle(call_id, tool, &subject, &outcome, body),
                }
            }
            .boxed(),
        );
        Ok(())
    }
}
