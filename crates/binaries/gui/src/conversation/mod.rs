//! The conversation pane: the active branch's transcript and the composer.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::{Control, Elevation, Extent, Radius};

use crate::theme::IconSize;

use crate::theme::Type;

use crate::ui::{SizeClass, Spacing};

use client_state::view::{SessionView, SyncState, TurnView};
use iced::widget::{Space, column, container, responsive, row, stack};
use iced::{Center, Element, Fill, Length};

use crate::anim::{reveal, veil};
use crate::app::{App, Layer, Message, layers::gate};
use crate::icons::{Icon, icon};
use crate::theme::{self, Motion};
use crate::ui::Submit;
use crate::ui::{
    Action, ActionKind, ActionState, Ctx, Editor, EditorHeight, EditorState, Line, SEMIBOLD,
    TipPosition, keyed_column,
};
use prepared::Estimate;

mod ahead;
pub(crate) mod branch;
mod changes;
mod context;
mod delivery;
pub(crate) mod ending;
mod entries;
pub(crate) mod keys;
pub(crate) mod link;
pub(crate) mod pending;
mod pickers;
pub(crate) mod prepared;
pub(crate) mod script;
pub(crate) mod tool;
pub(crate) mod window;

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

/// The placeholder of a session that could not be followed.
fn open_failed<'a>(
    l: Ctx,
    session: client_state::view::Q<client_state::re_exports::SessionId>,
    reason: &str,
) -> Element<'a, Message> {
    container(
        column![
            l.label("The session could not be opened", Type::Title, l.pal.text)
                .font(SEMIBOLD),
            l.label(reason.to_owned(), Type::Prose, l.pal.muted),
            Action::new(
                "Try again",
                ActionKind::Secondary,
                ActionState::Enabled(Message::SelectSession(session)),
            )
            .view(l),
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
            approvals: &app.approvals,
            scripts: &app.scripts,
            model: &app.model,
            connected: app.sink.is_some(),
            prepared: app.model.prepared.get(&view.session).map(AsRef::as_ref),
            work: client_state::view::WorkStatus::of(view),
            regenerate: branch::regenerate_target(view),
            plans: plan_cx(app, l, view),
            summaries: &app.summaries,
            edit: app.layers.resend(),
        };
        let positions = view.branch_positions();
        let active: Vec<_> = view.active_turns().collect();
        let frame = frame(app, l, view, &active);
        let rows = active.iter().enumerate().map(|(index, &t)| {
            let key = keys::TurnKey {
                session: view.session,
                turn: t.id,
            };
            let position = positions.get(&t.id).copied();
            let row = window::slot(&frame, index, move || entries::turn(cx, t, position));
            (key, row)
        });
        let rows = keyed_column(rows).spacing(l.space(Spacing::Xl));
        (frame, rows)
    });
    let (frame, turns) = turns.map_or_else(
        || {
            (
                app.scroll.frame(Vec::new(), |_| 0.0, span(app, l), []),
                None,
            )
        },
        |(frame, rows)| (frame, Some(rows)),
    );
    let ahead = view.and_then(|view| ahead::view(app, l, view));
    let plan = view.and_then(|view| {
        let card = crate::plans::card(plan_cx(app, l, view), crate::plans::waiting(view)?);
        Some(gate(card, app.layers.inline().is_none()))
    });
    let content = column![
        turns,
        plan,
        ahead,
        delivery,
        Space::new().height(l.space(Spacing::Xl))
    ]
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
    .height(Fill);
    let list = window::keeper(frame, Message::ChatScrolled, list);
    let mut layers: Vec<Element<'a, Message>> = vec![list];
    // Session switch: the new transcript fades in from the background.
    layers.push(veil(
        p.bg,
        app.switch_start,
        crate::settings::motion(Motion::Base.duration(), l.reduce),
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
        container(reveal(pill, live && !app.scroll.follow(), l.reduce))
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

fn plan_cx<'a>(app: &'a App, l: Ctx, view: &'a SessionView) -> crate::plans::PlanCx<'a> {
    crate::plans::PlanCx {
        look: l,
        view,
        model: &app.model,
        plans: &app.plans,
        prepared: app.model.prepared.get(&view.session).map(AsRef::as_ref),
        toggled: &app.toggled,
        permissions: app.session_permissions(),
        connected: app.sink.is_some(),
    }
}

fn span(app: &App, l: Ctx) -> window::Span {
    // Until the first layout the window is at least as tall as the transcript.
    let viewport = app.viewport.height;
    window::Span {
        base: l.space(gutter(l)),
        spacing: l.space(Spacing::Xl),
        viewport,
        overscan: if app.perf.reduced() {
            viewport * theme::SLOW_OVERSCAN
        } else {
            viewport
        },
    }
}

/// Plans which of `turns` to build.
fn frame(app: &App, l: Ctx, view: &SessionView, turns: &[&TurnView]) -> std::rc::Rc<window::Frame> {
    let asks = |turn: &TurnView, key: crate::approvals::Key| {
        view.session == key.0
            && turn
                .tool_calls()
                .any(|call| call.approval.as_ref().is_some_and(|a| a.id == key.1))
    };
    // A turn with an open editor stays built wherever it is scrolled to.
    let edited = |turn: &TurnView| match app.layers.inline() {
        Some(Layer::Resend(edit)) => edit.session == view.session && edit.turn == turn.id,
        Some(Layer::ApprovalEditor(edit)) => asks(turn, edit.0),
        _ => false,
    };
    let edited = app
        .layers
        .inline()
        .and_then(|_| turns.iter().position(|turn| edited(turn)));
    // So does the turn of the card the keyboard moves to.
    let pinned = edited.or_else(|| {
        let key = app
            .approvals
            .focused()
            .filter(|key| key.0 == view.session)?;
        let (turn, ..) = view
            .pending_approvals()
            .find(|(_, _, approval)| approval.id == key.1)?;
        turns.iter().position(|shown| shown.id == turn.id)
    });
    let prepared = app.model.prepared.get(&view.session);
    let width = app.viewport.width.min(l.extent(Extent::Column));
    let estimate = |index: usize| {
        turns.get(index).map_or(0.0, |turn| {
            prepared
                .and_then(|prepared| prepared.turn(turn))
                .map_or_else(|| Estimate::of(turn), |turn| turn.estimate())
                .height(l, width)
                + marks_height(l, prepared.map(AsRef::as_ref), turn)
        })
    };
    let ids = turns.iter().map(|turn| turn.id).collect();
    app.scroll.frame(ids, estimate, span(app, l), pinned)
}

/// The likely height of the summary markers of `turn`.
fn marks_height(l: Ctx, prepared: Option<&prepared::PreparedSession>, turn: &TurnView) -> f32 {
    // A closed marker: its title, two lines and the buttons.
    let rows = [Control::Md, Control::Md, Control::Md, Control::Md];
    let marks = prepared.map_or(0, |it| it.summaries().marks(turn.id).len());
    let height: f32 = rows.into_iter().map(|row| l.control(row)).sum();
    height * f32::from(u16::try_from(marks).unwrap_or(u16::MAX))
}

/// What the empty message field says.
pub(crate) fn composer_hint(app: &App) -> &'static str {
    let view = app.active.and_then(|id| app.model.transcript(id));
    // A message typed now asks for changes to the plan.
    if view.is_some_and(|view| crate::plans::waiting(view).is_some()) {
        return client_present::plan_hint();
    }
    let started = view.is_some_and(|view| !view.turns.is_empty());
    let working = view.and_then(client_state::view::WorkStatus::of).is_some();
    client_present::composer_hint(started, working)
}

fn composer<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    let p = l.pal;
    let input = Editor::new(
        l,
        &app.input,
        EditorState::Editable(Box::new(Message::Edit)),
    )
    .id(INPUT_ID)
    .placeholder(composer_hint(app))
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
    match app.active.zip(crate::choices::waiting(app)) {
        // A long question needs to know how much room there is.
        Some(asked) => {
            responsive(move |size| pane(app, l, question(app, l, &asked, size.height))).into()
        }
        None => pane(app, l, composer(app, l)),
    }
}

/// The conversation above `input`, the message field or what stands in its place.
fn pane<'a>(app: &'a App, l: Ctx, input: Element<'a, Message>) -> Element<'a, Message> {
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
            let failure = app
                .open_failure
                .as_ref()
                .filter(|(failed, _)| *failed == id)
                .map(|(_, error)| error.to_string());
            if delivery.is_some()
                || view.is_some_and(|view| !view.turns.is_empty() || view.ahead.is_some())
            {
                transcript(app, l, view, delivery)
            } else if let Some(reason) = failure {
                open_failed(l, id, &reason)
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
        .map(|id| {
            (
                pending::view(app, l, id),
                crate::summaries::left_out(app, l),
            )
        })
        .filter(|(lines, left_out)| lines.is_some() || left_out.is_some())
        .map(|(lines, left_out)| {
            container(column![left_out, lines].spacing(l.space(Spacing::Sm)))
                .max_width(l.extent(Extent::Column))
                .padding(iced::padding::horizontal(l.space(gutter(l))).bottom(l.space(Spacing::Sm)))
        });
    column![
        main,
        container(pending).center_x(Fill),
        container(gate(input, app.layers.inline().is_none()))
            .center_x(Fill)
            .padding(iced::padding::bottom(l.space(match l.size {
                SizeClass::Compact => Spacing::Sm,
                SizeClass::Medium | SizeClass::Wide => Spacing::Lg,
            })))
    ]
    .into()
}

/// The question which model writes a summary, in at most its share of `height`.
fn question<'a>(
    app: &App,
    l: Ctx,
    asked: &(
        client_state::view::Q<client_state::re_exports::SessionId>,
        client_present::ChoiceCard,
    ),
    height: f32,
) -> Element<'a, Message> {
    let cap = height * theme::QUESTION_SHARE;
    container(crate::choices::card(app, l, asked.0, &asked.1, cap))
        .max_width(l.extent(Extent::Column))
        .padding(iced::padding::horizontal(l.space(gutter(l))))
        .into()
}
