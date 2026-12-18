//! Desktop wording and follow-up actions for notices.
use crate::prelude::*;

use client_present::{NextStep, Wording};
use client_state::re_exports::MasterId;
use iced::Element;

use crate::connection::ConnMsg;
use crate::perf::Work;
use crate::ui::Ctx;

use super::super::Message;
use super::{Cause, Notice, Severity};

#[derive(Clone, Copy, Debug)]
pub(crate) enum LocalOperation {
    SaveUi,
    Shutdown,
    CloseCheck,
    Submit,
    OpenSession,
    OpenLink,
    OpenQueue,
    RefreshQueue,
    RefreshOffers,
    QueueChange(Option<client_state::view::MutationKind>),
}

impl LocalOperation {
    fn title(self) -> &'static str {
        match self {
            Self::SaveUi => "Window preferences could not be saved",
            Self::Shutdown => "The client did not stop cleanly",
            Self::CloseCheck => "The current changes could not be verified",
            Self::Submit => "The request was not sent",
            Self::OpenSession => "The session could not be opened",
            Self::OpenLink => "The link could not be opened",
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
            Self::UndoUnavailable => Wording::label("Undo is no longer available"),
            Self::Stalled(stall) => Wording {
                headline: format!(
                    "The window stopped responding for {:.1} s",
                    stall.lasted.as_secs_f64()
                )
                .into(),
                detail: Some(
                    format!(
                        "It was busy {}. Details are in the log.",
                        match stall.work {
                            Work::Update => "applying a change",
                            Work::View => "building the window",
                            Work::Layout => "laying out the window",
                            Work::Event => "handling input",
                            Work::Draw => "drawing the window",
                        }
                    )
                    .into(),
                ),
                next: None,
            },
            Self::RendererFallback(crate::renderer::Backend::Software) => {
                Wording::label("Drawing without the GPU, so the app is slow. The log says why")
            }
            Self::RendererFallback(_) => Wording::label(
                "Vulkan did not work, drawing with OpenGL. This can be slow; the log says why",
            ),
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
            Message::NewSession(crate::new_session::NewSessionMsg::Open),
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
        | NextStep::UpdateMaster
        | NextStep::RestartMaster { .. }
        | NextStep::ReviewBilling
        | NextStep::ReviewWorkspace => None,
    }
}

fn attribution(model: &crate::model::Model, notice: &Notice) -> Option<String> {
    notice
        .master
        .map(|master| crate::labels::master_label(model, master))
}

/// The notice cards, oldest first.
pub(in crate::app) fn view(app: &crate::app::App, ctx: Ctx) -> Vec<Element<'_, Message>> {
    use crate::ui::{Action, ActionKind, ActionState, notice};

    let rows = app.notices.shown.iter().map(|record| {
        let mut wording = record.cause.wording(record.master);
        let mut details: Vec<String> = wording
            .detail
            .take()
            .map(|text| text.into_owned())
            .into_iter()
            .collect();
        let context = [
            attribution(&app.model, record),
            record.at.map(|at| ctx.clock.when(at)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        if !context.is_empty() {
            details.push(context);
        }
        if !details.is_empty() {
            wording.detail = Some(details.join("\n").into());
        }
        let follow_up = action(record, wording.next).map(|(label, message)| {
            Action::new(label, ActionKind::Secondary, ActionState::Enabled(message))
        });
        let actions = follow_up
            .into_iter()
            .chain([crate::ui::dismiss_action(Message::DismissNotice(record.id))]);
        crate::app::layers::item_gate(
            notice(ctx, record.severity, &wording, actions),
            format!("notice:{:?}", record.id),
        )
    });
    rows.collect()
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
    fn a_repeated_cause_replaces_its_twin_per_master() {
        let model = crate::demo::model().unwrap();
        let studio = model.masters.first().unwrap().id;
        let other = MasterId::from_static_pub(&[23; 32]);
        let mut app = crate::app::App::new(model, crate::persist::UiState::default(), true, None);
        for master in [Some(studio), Some(other), Some(studio), None, None] {
            app.notice(Severity::Error, Cause::TaskStopped, master);
        }
        assert_eq!(app.notices.len(), 3);
        let newest = app.notices.shown.last().unwrap();
        assert_eq!(newest.master, None, "the repeat is the newest");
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
