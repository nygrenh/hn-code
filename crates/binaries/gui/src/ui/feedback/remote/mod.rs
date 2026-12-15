//! Fetch feedback that preserves usable cached data.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::{Wording, failure};
use client_state::view::{Fetch, Remote, RemoteSource};
use iced::widget::column;
use iced::{Element, Length};

use crate::app::{Message, Severity};
use crate::theme::Type;

use super::super::{Action, ActionKind, ActionState, Ctx, Spacing, notice, para};

pub(crate) struct EmptyState {
    text: Option<Wording>,
    severity: Severity,
    empty: Wording,
    retry: Option<Message>,
    known: bool,
}

impl EmptyState {
    pub(crate) fn of<T>(remote: &Remote<T>, empty: Wording, retry: Message) -> Self {
        let stale = matches!(remote.source, RemoteSource::Cache) && remote.value.is_some();
        let (text, severity, retry) = match (&remote.fetch, remote.value.is_some(), stale) {
            (Fetch::Idle, _, true) => (
                Some(Wording::label("Showing saved data")),
                Severity::Info,
                None,
            ),
            (Fetch::Idle, _, false) => (None, Severity::Info, None),
            (Fetch::InFlight, true, true) => (
                Some(Wording::label("Refreshing saved data")),
                Severity::Info,
                None,
            ),
            (Fetch::InFlight, true, false) => {
                (Some(Wording::label("Refreshing")), Severity::Info, None)
            }
            (Fetch::InFlight, false, _) => (Some(Wording::label("Loading")), Severity::Info, None),
            (Fetch::Failed(problem), has_value, _) => {
                let reason = failure(problem, None);
                let wording = if has_value {
                    Wording::label("Could not refresh data").with_detail(reason.headline)
                } else {
                    reason
                };
                (Some(wording), Severity::Warning, Some(retry))
            }
        };
        let known = remote.value.is_some() || matches!(remote.fetch, Fetch::Idle);
        Self {
            text,
            severity,
            empty,
            retry,
            known,
        }
    }

    pub(crate) fn view<'a>(
        self,
        ctx: Ctx,
        content: Option<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let mut rows = column![]
            .spacing(ctx.space(Spacing::Sm))
            .width(Length::Fill);
        if let Some(status) = self.text {
            if let Some(retry) = self.retry {
                rows = rows.push(notice(
                    ctx,
                    self.severity,
                    &status,
                    [Action::new(
                        "Retry",
                        ActionKind::Secondary,
                        ActionState::Enabled(retry),
                    )],
                ));
            } else {
                rows = rows.push(para(
                    ctx,
                    status.headline.into_owned(),
                    Type::Small,
                    ctx.pal.muted,
                ));
            }
        }
        if self.known && content.is_none() {
            rows = rows.push(para(
                ctx,
                self.empty.headline.into_owned(),
                Type::Body,
                ctx.pal.text,
            ));
            if let Some(detail) = self.empty.detail {
                rows = rows.push(para(ctx, detail.into_owned(), Type::Small, ctx.pal.muted));
            }
        }
        if let Some(content) = content {
            rows = rows.push(content);
        }
        rows.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prelude::*;
    use client_state::view::IntentFailure;

    #[test]
    fn distinguishes_loading_cached_refresh_and_failure() {
        let make =
            |remote: &Remote<()>| EmptyState::of(remote, Wording::label("No data"), Message::Noop);
        let remote = Remote {
            value: None,
            fetch: Fetch::InFlight,
            source: RemoteSource::Live,
        };
        let loading = make(&remote);
        assert!(loading.text.is_some_and(|text| text.headline == "Loading"));
        assert!(loading.retry.is_none());
        let remote = Remote {
            value: Some(()),
            fetch: Fetch::InFlight,
            source: RemoteSource::Cache,
        };
        assert!(
            make(&remote)
                .text
                .is_some_and(|text| text.headline == "Refreshing saved data")
        );
        let failed = make(&Remote {
            fetch: Fetch::Failed(IntentFailure::Timeout),
            ..remote
        });
        assert!(
            failed
                .text
                .is_some_and(|text| text.headline == "Could not refresh data")
        );
        assert!(failed.retry.is_some());
    }
}
