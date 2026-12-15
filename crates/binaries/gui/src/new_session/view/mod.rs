//! The new-session screen.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::{Action as Perm, Case};
use client_state::re_exports::{ProfileId, ProjectId};
use client_state::view::{Permission, Q, SessionDefaults};
use iced::Element;
use iced::widget::column;

use crate::app::Message;
use crate::icons::Icon;
use crate::launch::Model;
use crate::theme::Type;
use crate::ui::{
    Action, ActionKind, ActionState, Callout, ChoiceRow, Ctx, Mark, Modal, ModalSize, Spacing,
    Tone, para, section,
};

use super::{NewSession, NewSessionMsg, Where};

fn msg(message: NewSessionMsg) -> Message {
    Message::NewSession(message)
}

/// A registered project, as listed.
pub(crate) struct ProjectRow {
    pub(crate) id: Q<ProjectId>,
    pub(crate) name: String,
    pub(crate) path: String,
}

/// What the screen shows beyond its own state.
pub(crate) struct Props<'a> {
    pub(crate) screen: &'a NewSession,
    pub(crate) projects: Vec<ProjectRow>,
    pub(crate) defaults: Option<SessionDefaults>,
    /// Profiles of the master, for the model override.
    pub(crate) models: Vec<(ProfileId, String)>,
}

fn project_rows<'a>(ctx: Ctx, props: &Props<'a>) -> Element<'a, Message> {
    let screen = props.screen;
    let mut rows = column![].spacing(ctx.space(Spacing::Xxs));
    for project in &props.projects {
        rows = rows.push(
            ChoiceRow::new(
                project.name.clone(),
                Mark::Tick(screen.place == Where::Project(project.id)),
                ActionState::Enabled(msg(NewSessionMsg::Project(project.id))),
            )
            .icon(Icon::Folder)
            .meta(project.path.clone())
            .view(ctx),
        );
    }
    if let Some(folder) = &screen.folder {
        rows = rows.push(
            ChoiceRow::new(
                folder.name.clone(),
                Mark::Tick(matches!(screen.place, Where::Folder(_))),
                ActionState::Enabled(msg(NewSessionMsg::Folder)),
            )
            .icon(Icon::Folder)
            .meta(client_present::folder_fact(folder.head.as_deref()))
            .view(ctx),
        );
    }
    let browse = if props.projects.is_empty() && screen.folder.is_none() {
        client_present::choose_folder()
    } else {
        client_present::choose_another_folder()
    };
    rows.push(
        Action::new(
            browse.headline(Case::Sentence),
            ActionKind::Secondary,
            ActionState::Enabled(msg(NewSessionMsg::Browse)),
        )
        .icon(Icon::Folder)
        .view(ctx),
    )
    .into()
}

fn permissions<'a>(ctx: Ctx, defaults: Option<SessionDefaults>) -> Element<'a, Message> {
    let Some(defaults) = defaults else {
        return para(
            ctx,
            client_present::reading_defaults().headline(Case::Sentence),
            Type::Small,
            ctx.pal.muted,
        )
        .into();
    };
    let change = Action::new(
        client_present::change_defaults().headline(Case::Sentence),
        ActionKind::Ghost,
        ActionState::Enabled(msg(NewSessionMsg::Defaults)),
    );
    if defaults.run_commands == Permission::Allow {
        let warning = client_present::commands_not_sandboxed();
        return Callout::new(Tone::Warning, warning.headline.into_owned())
            .body(
                warning
                    .detail
                    .map(std::borrow::Cow::into_owned)
                    .unwrap_or_default(),
            )
            .icon(Icon::Shield)
            .actions([change])
            .view(ctx);
    }
    let lines = [
        client_present::permission(Perm::Edit, defaults.edit),
        client_present::permission(Perm::RunCommands, defaults.run_commands),
    ];
    column(
        lines
            .into_iter()
            .map(|line| para(ctx, line.headline.into_owned(), Type::Small, ctx.pal.muted).into()),
    )
    .push(change.view(ctx))
    .spacing(ctx.space(Spacing::Xs))
    .into()
}

fn advanced<'a>(ctx: Ctx, props: &Props<'a>) -> Option<Element<'a, Message>> {
    if props.models.len() < 2 {
        return None;
    }
    let open = props.screen.advanced;
    let toggle = Action::new(
        "Advanced",
        ActionKind::Ghost,
        ActionState::Enabled(msg(NewSessionMsg::Advanced(!open))),
    )
    .icon(if open {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    })
    .view(ctx);
    let mut body = column![toggle].spacing(ctx.space(Spacing::Sm));
    if open {
        let saved = client_present::saved_model().headline(Case::Sentence);
        let mut rows = column![
            ChoiceRow::new(
                saved,
                Mark::Tick(props.screen.model == Model::Saved),
                ActionState::Enabled(msg(NewSessionMsg::Model(Model::Saved))),
            )
            .view(ctx)
        ]
        .spacing(ctx.space(Spacing::Xxs));
        for (id, name) in &props.models {
            rows = rows.push(
                ChoiceRow::new(
                    name.clone(),
                    Mark::Tick(props.screen.model == Model::Profile(*id)),
                    ActionState::Enabled(msg(NewSessionMsg::Model(Model::Profile(*id)))),
                )
                .view(ctx),
            );
        }
        body = body.push(section(
            ctx,
            &client_present::session_model_heading().headline(Case::Sentence),
            rows,
        ));
    }
    Some(body.into())
}

/// The body of the screen.
pub(crate) fn body<'a>(ctx: Ctx, props: &Props<'a>) -> Element<'a, Message> {
    let mut body = column![
        section(
            ctx,
            &client_present::project_heading().headline(Case::Sentence),
            project_rows(ctx, props),
        ),
        permissions(ctx, props.defaults),
    ]
    .spacing(ctx.space(Spacing::Lg));
    if let Some(advanced) = advanced(ctx, props) {
        body = body.push(advanced);
    }
    if let Some(launch) = &props.screen.launch {
        body = body.push(crate::launch::status(
            ctx,
            launch,
            msg(NewSessionMsg::Retry),
        ));
    }
    body.into()
}

pub(crate) fn view<'a>(ctx: Ctx, props: &Props<'a>) -> Element<'a, Message> {
    let screen = props.screen;
    let busy = screen.launch.as_ref().is_some_and(|launch| launch.busy());
    let start = match (&screen.place, busy) {
        (_, true) => ActionState::Pending,
        (Where::None, false) => ActionState::Disabled(client_present::start_blocked(
            client_present::StartBlock::NoProject,
        )),
        _ => ActionState::Enabled(msg(NewSessionMsg::Start)),
    };
    Modal::new(
        ctx,
        client_present::new_session_title().headline(Case::Sentence),
        ModalSize::Medium,
        body(ctx, props),
        [
            Action::new(
                "Cancel",
                ActionKind::Secondary,
                ActionState::Enabled(Message::DismissLayer),
            ),
            Action::new(
                client_present::start_session().headline(Case::Sentence),
                ActionKind::Primary,
                start,
            ),
        ],
        Some(Message::DismissLayer),
    )
    .into()
}
