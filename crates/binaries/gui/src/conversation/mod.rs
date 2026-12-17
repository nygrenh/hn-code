//! The conversation pane: the active branch's transcript and the composer.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::{Control, Elevation, Extent, Radius};

use crate::theme::IconSize;

use crate::theme::Type;

use crate::ui::{SizeClass, Spacing};

use client_state::view::{SessionView, SyncState};
use iced::widget::{Space, column, container, responsive, row, stack};
use iced::{Center, Element, Fill, Length};

use crate::anim::{reveal, veil};
use crate::app::{App, Message, layers::gate};
use crate::icons::{Icon, icon};
use crate::theme::{self, Motion};
use crate::ui::Submit;
use crate::ui::{
    Action, ActionKind, ActionState, Ctx, Editor, EditorHeight, EditorState, Line, SEMIBOLD,
    TipPosition, keyed_column,
};

pub(crate) mod branch;
mod changes;
mod delivery;
pub(crate) mod ending;
mod entries;
pub(crate) mod keys;
pub(crate) mod link;
pub(crate) mod pending;
mod pickers;
pub(crate) mod prepared;
pub(crate) mod tool;

/// Transcript scrollable id.
pub(crate) const LIST_ID: &str = "transcript";
/// Composer id.
pub(crate) const INPUT_ID: &str = "composer";
/// Edit-and-resend editor id.
pub(crate) const EDIT_ID: &str = "edit-resend";

fn empty<'a>(l: Ctx, title: &'a str, hint: &'a str) -> Element<'a, Message> {
    let p = l.pal;
    container(
        column![
            container(icon(Icon::Sparkles, l.icon_size(IconSize::Xl), p.accent))
                .center(l.control(Control::Lg))
                .style(theme::pill(p.accent_soft(), l.radius(Radius::Xxl))),
            l.label(title, Type::Title, p.text).font(SEMIBOLD),
            l.label(hint, Type::Prose, p.muted),
        ]
        .spacing(l.space(Spacing::Md))
        .align_x(Center),
    )
    .center(Fill)
    .into()
}

/// The margin around the transcript and composer.
fn gutter(l: Ctx) -> Spacing {
    match l.size {
        SizeClass::Compact => Spacing::Md,
        SizeClass::Medium | SizeClass::Wide => Spacing::Xl,
    }
}

fn transcript<'a>(
    app: &'a App,
    l: Ctx,
    view: Option<&'a SessionView>,
    delivery: Option<Element<'static, Message>>,
) -> Element<'a, Message> {
    let p = l.pal;
    let turns = view.map(|view| {
        let cx = entries::TranscriptCtx {
            look: l,
            session: view.session,
            toggled: &app.toggled,
            layers: &app.layers,
            model: &app.model,
            connected: app.sink.is_some(),
            prepared: app.model.prepared.get(&view.session).map(AsRef::as_ref),
            work: client_state::view::WorkStatus::of(view),
            regenerate: branch::regenerate_target(view),
            edit: app.layers.resend(),
        };
        let positions = view.branch_positions();
        keyed_column(view.active_turns().map(|t| {
            let key = keys::TurnKey {
                session: view.session,
                turn: t.id,
            };
            (key, entries::turn(cx, t, positions.get(&t.id).copied()))
        }))
        .spacing(l.space(Spacing::Xl))
    });
    let content = column![turns, delivery, Space::new().height(l.space(Spacing::Xl))]
        .spacing(l.space(Spacing::Xl));
    let margin = l.space(gutter(l));
    let list = crate::ui::Scroll::new(
        l,
        container(
            container(content)
                .max_width(l.extent(Extent::Column))
                .padding(margin),
        )
        .center_x(Fill),
    )
    .id(LIST_ID)
    .on_scroll(|v| {
        let max = (v.content_bounds().height - v.bounds().height).max(0.0);
        Message::ChatScrolled(v.absolute_offset().y, max)
    })
    .height(Fill);
    let mut layers: Vec<Element<'a, Message>> = vec![list.into()];
    // Session switch: the new transcript fades in from the background.
    layers.push(veil(
        p.bg,
        app.switch_start,
        crate::settings::motion(Motion::Base.duration(), l.reduce),
        app.restore.then_some(Message::SwitchShown),
    ));
    let pill = Action::new(
        "Jump to latest",
        ActionKind::Secondary,
        ActionState::Enabled(Message::JumpLatest),
    )
    .icon(Icon::ArrowDown)
    .view(l);
    let live = view.is_some_and(|view| view.sync == SyncState::Live);
    layers.push(gate(
        container(reveal(pill, live && !app.follow, l.reduce))
            .width(Fill)
            .height(Fill)
            .align_x(Center)
            .align_y(iced::alignment::Vertical::Bottom)
            .padding(iced::padding::bottom(l.space(Spacing::Md)))
            .into(),
        app.layers.inline().is_none(),
    ));
    stack(layers).into()
}

fn composer<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    let p = l.pal;
    let view = app.active.and_then(|id| app.model.transcript(id));
    let started = view.is_some_and(|view| !view.turns.is_empty());
    let working = view.and_then(client_state::view::WorkStatus::of).is_some();
    let input = Editor::new(
        l,
        &app.input,
        EditorState::Editable(Box::new(Message::Edit)),
    )
    .id(INPUT_ID)
    .placeholder(client_present::composer_hint(started, working))
    .height(EditorHeight::Composer)
    .submit(Submit::Enter, crate::app::CommandId::Send.press());
    let toolbar = responsive(move |size| toolbar(app, l, size.width)).height(Length::Shrink);
    let body = container(column![input, toolbar].spacing(l.space(Spacing::Sm)))
        .padding(l.space(Spacing::Md))
        .style(theme::composer(p, true, l.radius(Radius::Xxl)));
    let body = crate::ui::shadowed(body, l.elevation(Elevation::Raised), l.radius(Radius::Xxl));
    container(body)
        .max_width(l.extent(Extent::Column))
        .padding(iced::padding::horizontal(l.space(gutter(l))))
        .into()
}

/// Chips, status and Send in `width`; Send stays pinned and the chips give way.
fn toolbar<'a>(app: &'a App, l: Ctx, width: f32) -> Element<'a, Message> {
    let (status, routine) = app.composer_note();
    let status = Line::new(l, status).size(Type::Caption).color(l.pal.muted);
    let roomy = width >= l.extent(Extent::ComposerStatus);
    // The labelled Stop takes room the chips would otherwise have.
    let stop = if app.show_stop() {
        l.control(Control::Md) * 2.0
    } else {
        0.0
    };
    let room = width - stop;
    let chips = pickers::view(
        app,
        l,
        room < l.extent(Extent::ChipLabels),
        room < l.extent(Extent::PermissionLabel),
    );
    let mut line = row![container(chips).width(Fill).clip(true)]
        .spacing(l.space(Spacing::Sm))
        .align_y(Center);
    // Without room, news still shows above the row and routine status goes.
    let above = if roomy {
        line = line.push(status);
        None
    } else {
        (!routine).then_some(status)
    };
    if app.show_stop() {
        line = line.push(app.command_icon(crate::app::CommandId::Stop, l, false, TipPosition::Top));
    }
    line = line.push(app.command_icon(crate::app::CommandId::Send, l, false, TipPosition::Top));
    column![above, line].spacing(l.space(Spacing::Xs)).into()
}

/// The pane body for the active session.
pub(crate) fn view<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    let main = match app.active {
        None if app.no_master() => container(
            column![
                empty(
                    l,
                    "Connect to a master",
                    "A master stores your projects and runs sessions."
                ),
                Action::new(
                    "Connect",
                    ActionKind::Primary,
                    ActionState::Enabled(crate::app::CommandId::AddMaster.press())
                )
                .view(l),
            ]
            .spacing(l.space(Spacing::Sm))
            .align_x(Center),
        )
        .center(Fill)
        .into(),
        None if app.model.list.sessions.is_empty() => {
            empty(l, "No sessions yet", "Start a session from the sidebar.")
        }
        None => empty(
            l,
            "No session selected",
            "Pick a session in the sidebar or the palette.",
        ),
        Some(id) => {
            let view = app.model.transcript(id);
            let delivery = delivery::view(app, l, id);
            if delivery.is_some() || view.is_some_and(|view| !view.turns.is_empty()) {
                transcript(app, l, view, delivery)
            } else if view.is_some() {
                empty(
                    l,
                    "What are we building?",
                    "Ask a question, describe a change, or paste an error.",
                )
            } else {
                empty(
                    l,
                    "Transcript not loaded",
                    "The conversation appears after the session connects.",
                )
            }
        }
    };
    let pending = app
        .active
        .and_then(|id| pending::view(app, l, id))
        .map(|lines| {
            container(lines)
                .max_width(l.extent(Extent::Column))
                .padding(iced::padding::horizontal(l.space(gutter(l))).bottom(l.space(Spacing::Sm)))
        });
    column![
        main,
        container(pending).center_x(Fill),
        container(gate(composer(app, l), app.layers.inline().is_none()))
            .center_x(Fill)
            .padding(iced::padding::bottom(l.space(match l.size {
                SizeClass::Compact => Spacing::Sm,
                SizeClass::Medium | SizeClass::Wide => Spacing::Lg,
            })))
    ]
    .into()
}
