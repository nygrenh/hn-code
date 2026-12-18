//! The masters pane: an overlay with the master list and the selected master.
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use client_state::view::MasterPhase;
use iced::widget::{Space, column, container, row};
use iced::{Color, Element, Fill};

use crate::app::{App, Message};
use crate::model::phase_text;
use crate::theme::Pal;
use crate::ui::{
    Action, ActionKind, ActionState, Ctx, Field, FieldState, ListRow, Modal, ModalSize, SEMIBOLD,
    SizeClass,
};

use super::update::msg;
use super::{ConnMsg, Connections, MasterEntry, Status};

mod detail;
mod master;

/// The dot colour of a phase and whether it pulses.
fn phase_tone(p: Pal, phase: MasterPhase) -> (Color, bool) {
    match phase {
        MasterPhase::Ready => (p.green, false),
        MasterPhase::Disconnected => (p.faint, false),
        MasterPhase::Revoked
        | MasterPhase::WrongMaster
        | MasterPhase::VersionMismatch { .. }
        | MasterPhase::PairingRequired => (p.red, false),
        MasterPhase::Connecting
        | MasterPhase::Handshaking
        | MasterPhase::Negotiating
        | MasterPhase::Pairing
        | MasterPhase::Backoff { .. } => (p.amber, true),
    }
}

/// Converts a connection control into a semantic action.
pub(super) fn action<'a>(ctx: Ctx, label: &str, on: Option<ConnMsg>) -> Element<'a, Message> {
    let state = match on {
        Some(message) => ActionState::Enabled(msg(message)),
        None => ActionState::Disabled(client_present::Wording::label(
            "This action is unavailable during the current connection operation",
        )),
    };
    Action::new(label, ActionKind::Secondary, state).view(ctx)
}

pub(super) fn danger<'a>(ctx: Ctx, label: &str, on: ConnMsg) -> Element<'a, Message> {
    Action::new(label, ActionKind::Danger, ActionState::Enabled(msg(on))).view(ctx)
}

pub(super) fn heading<'a>(l: Ctx, name: &'a str) -> Element<'a, Message> {
    l.label(name, Type::Micro, l.pal.faint)
        .font(SEMIBOLD)
        .into()
}

pub(super) fn status_line(l: Ctx, status: &Status) -> Element<'_, Message> {
    let severity = status.severity();
    let wording = status.wording();
    let dismiss = Action::new(
        "Dismiss",
        ActionKind::Ghost,
        ActionState::Enabled(msg(ConnMsg::DismissStatus)),
    );
    let mut actions = Vec::new();
    if matches!(status, Status::StaleData { .. }) {
        actions.push(Action::new(
            "Start fresh",
            ActionKind::Primary,
            ActionState::Enabled(msg(ConnMsg::StartFresh)),
        ));
    }
    actions.push(dismiss);
    crate::ui::notice(l, severity, &wording, actions)
}

fn master_row<'a>(ctx: Ctx, c: &'a Connections, master: &'a MasterEntry) -> Element<'a, Message> {
    let selected = c.selected() == Some(master.id);
    let (color, _) = phase_tone(ctx.pal, master.phase);
    let last = master.last_ready.map_or_else(
        || String::from("Never connected"),
        |at| format!("Connected {}", ctx.clock.when(at)),
    );
    let show = Action::new(
        "Select",
        ActionKind::Ghost,
        ActionState::Enabled(msg(ConnMsg::Select(master.id))),
    )
    .selected(selected);
    let body = ListRow::new(ctx, client_present::master_name(&master.label), [show])
        .status(phase_text(master.phase), color)
        .meta(last);
    crate::app::layers::item_gate(body.into(), format!("master-row:{}", master.id))
}

fn list<'a>(l: Ctx, c: &'a Connections) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![heading(l, "MASTERS")].spacing(l.space(Spacing::Sm));
    if c.masters.is_empty() {
        col = col.push(l.label("No masters yet.", Type::Small, p.muted));
    }
    for m in &c.masters {
        col = col.push(master_row(l, c, m));
    }
    let add = action(l, "Add master…", Some(ConnMsg::AddOpen));
    column![col, add]
        .spacing(l.space(Spacing::Md))
        .width(Fill)
        .into()
}

fn right<'a>(l: Ctx, c: &'a Connections) -> Element<'a, Message> {
    let p = l.pal;
    match c.selected().and_then(|id| c.entry(id)) {
        Some(m) => crate::app::layers::item_gate(
            master::detail(l, c, m),
            format!("master-detail:{}", m.id),
        ),
        None => container(l.label("Select a master, or add one.", Type::Body, p.faint))
            .center(Fill)
            .into(),
    }
}

/// The pane over a dimmed scrim; clicking the scrim closes it.
pub(crate) fn view<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    let c = &app.connection;
    let left = list(l, c);
    let right = right(l, c);
    let panes: Element<'a, Message> = if l.size == SizeClass::Compact {
        column![left, right].spacing(l.space(Spacing::Md)).into()
    } else {
        row![
            container(left).width(iced::Length::FillPortion(2)),
            container(right).width(iced::Length::FillPortion(3))
        ]
        .spacing(l.space(Spacing::Md))
        .into()
    };
    let status = c.status.as_ref().map(|status| status_line(l, status));
    Modal::new(
        l,
        "Masters",
        ModalSize::Large,
        column![status, panes].spacing(l.space(Spacing::Sm)),
        [],
        Some(msg(ConnMsg::Close)),
    )
    .into()
}

pub(crate) fn add_view<'a>(
    app: &'a App,
    l: Ctx,
    owner: crate::app::LayerId,
    add: &'a super::AddForm,
) -> Element<'a, Message> {
    super::connect::view(
        l,
        &app.connection,
        owner,
        add,
        matches!(app.link, crate::app::Link::Live(_)),
    )
}

pub(crate) fn revoke_view(
    app: &App,
    l: Ctx,
    owner: crate::app::LayerId,
    target: client_state::view::Q<client_state::re_exports::DeviceId>,
) -> Element<'_, Message> {
    let name = app
        .connection
        .detail
        .as_ref()
        .filter(|detail| detail.master == target.master())
        .and_then(|detail| detail.devices.as_ref())
        .and_then(|devices| devices.iter().find(|row| row.id == *target.id()))
        .map_or_else(|| format!("device {}", target.id()), |row| row.name.clone());
    let master = app
        .connection
        .entry(target.master())
        .map_or_else(|| target.master().to_string(), |row| row.label.clone());
    Modal::new(
        l,
        "Revoke device access?",
        ModalSize::Small,
        iced::widget::column![
            crate::ui::para(l, format!("{name} on {master}"), Type::Body, l.pal.text),
            crate::ui::para(
                l,
                "This device will need a new connection link to connect again.",
                Type::Small,
                l.pal.muted,
            ),
        ]
        .spacing(l.space(Spacing::Sm)),
        [
            Action::new(
                "Revoke",
                ActionKind::Danger,
                ActionState::Enabled(crate::app::layers::owned_action(
                    owner,
                    msg(ConnMsg::RevokeConfirm),
                )),
            ),
            Action::new(
                "Cancel",
                ActionKind::Secondary,
                ActionState::Enabled(crate::app::layers::owned_action(
                    owner,
                    msg(ConnMsg::RevokeCancel),
                )),
            ),
        ],
        None,
    )
    .into()
}

pub(crate) fn remove_view(
    app: &App,
    l: Ctx,
    owner: crate::app::LayerId,
    ask: super::RemoveAsk,
) -> Element<'_, Message> {
    let Some(master) = app.connection.entry(ask.master) else {
        return Space::new().into();
    };
    Modal::new(
        l,
        "Remove master?",
        ModalSize::Small,
        iced::widget::column![
            crate::ui::para(
                l,
                client_present::master_name(&master.label),
                Type::Body,
                l.pal.text
            ),
            master::remove_confirm(l, owner, master, ask.revoke),
        ]
        .spacing(l.space(Spacing::Sm)),
        [
            Action::new(
                "Remove",
                ActionKind::Danger,
                ActionState::Enabled(crate::app::layers::owned_action(
                    owner,
                    msg(ConnMsg::RemoveConfirm),
                )),
            ),
            Action::new(
                "Cancel",
                ActionKind::Secondary,
                ActionState::Enabled(crate::app::layers::owned_action(
                    owner,
                    msg(ConnMsg::RemoveCancel),
                )),
            ),
        ],
        None,
    )
    .into()
}
