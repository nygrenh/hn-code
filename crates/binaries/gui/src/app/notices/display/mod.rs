//! Desktop wording and follow-up actions for notices.
use crate::prelude::*;

use client_present::{NextStep, Wording};
use client_state::re_exports::MasterId;
use iced::widget::{button, column, container, row};
use iced::{Element, Fill};

use crate::connection::ConnMsg;
use crate::theme;
use crate::ui::Look;

use super::super::Message;
use super::{Cause, Notice, Severity};

#[derive(Clone, Copy, Debug)]
pub(crate) enum LocalOperation {
    SaveUi,
    Submit,
    OpenSession,
    OpenQueue,
    RefreshQueue,
    RefreshOffers,
    QueueChange(Option<client_state::view::MutationKind>),
}

impl LocalOperation {
    fn title(self) -> &'static str {
        match self {
            Self::SaveUi => "Window preferences could not be saved",
            Self::Submit => "The request was not sent",
            Self::OpenSession => "The session could not be opened",
            Self::OpenQueue => "The queue could not be opened",
            Self::RefreshQueue => "The queue could not be refreshed",
            Self::RefreshOffers => "Model profiles could not be refreshed",
            Self::QueueChange(kind) => kind
                .and_then(crate::errors::failure_title)
                .unwrap_or("The queue change was not sent"),
        }
    }
}

impl Cause {
    pub(crate) fn wording(&self, master: Option<MasterId>) -> Wording {
        match self {
            Self::Client(event) => client_present::client_event(event)
                .unwrap_or_else(|| Wording::label("A session update needs attention")),
            Self::Failed {
                failure, context, ..
            } => {
                let mut wording = client_present::failure(failure, master);
                if let Some(title) = context.and_then(crate::errors::failure_title) {
                    let detail = crate::errors::wording_text(wording.clone());
                    wording = Wording::label(title).with_detail(detail);
                    wording.next = client_present::failure(failure, master).next;
                }
                wording
            }
            Self::Local { operation, source } => Wording::label(operation.title())
                .with_detail(source.to_string())
                .with_next(NextStep::Retry),
            Self::Link(reason) => reason.wording(),
            Self::State(warning) => warning.wording(),
            Self::Store(operation) => Wording::label(match operation {
                client_runtime::LocalStoreOperation::SaveCredential
                | client_runtime::LocalStoreOperation::SaveEntry => {
                    "The connection could not be saved"
                }
                client_runtime::LocalStoreOperation::Load => "Local data could not be read",
                client_runtime::LocalStoreOperation::QueueFull => {
                    "Local changes could not be saved yet"
                }
                _ => "Local data could not be saved",
            }),
            Self::CredentialStore => {
                Wording::label("The connection could not be saved on this computer")
                    .with_next(NextStep::Pair)
            }
            Self::TaskStopped => Wording::label("A background task stopped"),
            Self::WrongMaster => Wording::label("Master identity does not match")
                .with_detail("Verify the master's connection details before pairing again."),
            Self::NeedQueueConnection => Wording::label(crate::queue::EDIT_UNAVAILABLE),
            Self::QueueRequiresApp => Wording::label("Queue changes need a running app"),
            Self::EmptyQueueMessage => Wording::label("A queued message cannot be empty"),
            Self::SessionNotOpen => Wording::label("Open the session before changing its settings")
                .with_detail("Wait for the session to finish loading."),
            Self::WizardClosedWhileSending => Wording::label(
                "Changes may still appear in the list",
            )
            .with_detail("The master may have received the requests sent before the form closed."),
        }
    }
}

fn action(notice: &Notice, next: Option<NextStep>) -> Option<(&'static str, Message)> {
    match next? {
        NextStep::Reconnect { master } => Some((
            "Reconnect",
            Message::Connection(ConnMsg::Connect(master.or(notice.master)?)),
        )),
        NextStep::Pair => Some(("Open Masters", Message::Connection(ConnMsg::AddOpen))),
        NextStep::ReplaceKey { profile } => Some((
            "Replace key",
            Message::ReplaceProfileKey(client_state::view::Q::new(notice.master?, profile?)),
        )),
        NextStep::ChooseModel | NextStep::ChooseProfile | NextStep::ReviewProfile => Some((
            "Model profiles",
            Message::Profiles(crate::profiles::ProfilesMsg::Open),
        )),
        NextStep::NewSession => Some((
            "New session",
            Message::Catalog(crate::projects::CatalogMsg::Wizard(
                crate::projects::wizard::WizardMsg::Open(crate::projects::wizard::Kind::Session),
            )),
        )),
        NextStep::Refresh
            if matches!(notice.target, Some(client_state::view::Target::Session(_))) =>
        {
            let Some(client_state::view::Target::Session(session)) = notice.target else {
                return None;
            };
            Some(("Open session", Message::SelectSession(session)))
        }
        NextStep::Retry | NextStep::Refresh if notice.retry.is_some() => {
            Some(("Try again", Message::RetryNotice(notice.id)))
        }
        NextStep::Retry
        | NextStep::Refresh
        | NextStep::UpdateApp
        | NextStep::ReviewBilling
        | NextStep::ReviewWorkspace => None,
    }
}

fn attribution(model: &crate::model::Model, notice: &Notice) -> Option<String> {
    notice
        .master
        .map(|master| crate::labels::master_label(model, master))
}

pub(in crate::app) fn view(app: &crate::app::App, l: Look) -> Element<'_, Message> {
    let p = l.pal;
    let rows = app.notices.shown.iter().map(|notice| {
        let color = match notice.severity {
            Severity::Info => p.accent,
            Severity::Warning => p.amber,
            Severity::Error => p.red,
        };
        let wording = notice.cause.wording(notice.master);
        let mut text = column![l.label(wording.headline.into_owned(), 13.0, p.text)];
        if let Some(detail) = wording.detail {
            text = text.push(l.label(detail.into_owned(), 11.5, p.muted));
        }
        let context = [
            attribution(&app.model, notice),
            notice.at.map(|at| l.clock.when(at)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        if !context.is_empty() {
            text = text.push(l.label(context, 10.5, p.faint));
        }
        let mut bar = row![text.width(Fill)].spacing(8);
        if let Some((label, msg)) = action(notice, wording.next) {
            bar = bar.push(
                button(l.label(label, 12.0, p.text))
                    .style(theme::outline(p))
                    .on_press(msg),
            );
        }
        let bar = bar.push(
            button(l.label("Dismiss", 12.0, color))
                .style(theme::ghost(p, false, theme::R_SM))
                .on_press(Message::DismissNotice(notice.id)),
        );
        container(bar)
            .padding([6, 12])
            .style(theme::flat(theme::alpha(color, 0.12)))
            .into()
    });
    column(rows).spacing(3).into()
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    use super::*;
    use client_state::view::{IntentFailure, Target};

    #[test]
    fn each_notice_dismisses_independently_and_refresh_keeps_its_original_session() {
        let model = crate::demo::model().unwrap();
        let original = model.list.sessions.first().unwrap().id;
        let other = model
            .list
            .sessions
            .get(1)
            .map(|row| row.id)
            .expect("two demo sessions");
        let mut app = crate::app::App::new(model, crate::persist::UiState::default(), true, None);
        app.notice(
            Severity::Error,
            Cause::Failed {
                failure: IntentFailure::Abandoned,
                context: None,
                target: Some(Target::Session(original)),
            },
            Some(original.master()),
        );
        app.notice(Severity::Warning, Cause::TaskStopped, None);
        drop(app.update(Message::SelectSession(other)));
        assert_eq!(app.active, Some(other));
        let unrelated = app.notices.shown.last().unwrap().id;
        drop(app.update(Message::DismissNotice(unrelated)));
        let [failed] = app.notices.shown.as_slice() else {
            panic!("only the failed change should remain")
        };
        let (_, open) = action(failed, failed.cause.wording(failed.master).next).unwrap();
        drop(app.update(open));
        assert_eq!(app.active, Some(original));
    }
    #[test]
    fn identical_failure_causes_name_the_affected_master_even_with_a_blank_label() {
        let mut model = crate::demo::model().unwrap();
        let first = model.masters.first_mut().unwrap();
        first.label = " Studio ".into();
        let mut second = first.clone();
        let studio = first.id;
        let unnamed = MasterId::from_static_pub(&[19; 32]);
        second.id = unnamed;
        second.label = "  ".into();
        model.masters.push(second);
        let mut app = crate::app::App::new(model, crate::persist::UiState::default(), true, None);
        for master in [studio, unnamed] {
            app.notice(Severity::Error, Cause::TaskStopped, Some(master));
        }
        let [first, second] = app.notices.shown.as_slice() else {
            panic!("two master notices")
        };
        assert_eq!(attribution(&app.model, first).as_deref(), Some("Studio"));
        let fallback = attribution(&app.model, second).unwrap();
        assert!(fallback.starts_with("Unnamed master · "));
        assert_ne!(
            attribution(&app.model, first),
            attribution(&app.model, second)
        );
    }
}
