//! The masters entry, connection tones and the no-master empty state.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::{Control, Type};

use crate::ui::Spacing;

use client_state::re_exports::MasterId;
use client_state::view::MasterPhase;
use iced::widget::{column, container, row};
use iced::{Center, Color, Element};

use crate::app::{App, Link, Message};
use crate::connection::ConnMsg;
use crate::icons::Icon;
use crate::theme::Pal;
use crate::ui::{Action, ActionKind, ActionState, Ctx, Tip};

/// The dot colour of a phase and whether it pulses.
pub(crate) fn phase_tone(p: Pal, phase: MasterPhase) -> (Color, bool) {
    match phase {
        MasterPhase::Ready => (p.green, false),
        MasterPhase::Connecting
        | MasterPhase::Handshaking
        | MasterPhase::Negotiating
        | MasterPhase::Pairing
        | MasterPhase::Backoff { .. } => (p.amber, true),
        MasterPhase::Disconnected => (p.faint, false),
        MasterPhase::Revoked
        | MasterPhase::WrongMaster
        | MasterPhase::VersionMismatch { .. }
        | MasterPhase::PairingRequired => (p.red, false),
    }
}

/// The first master that needs the user's attention.
fn attention(app: &App) -> Option<MasterId> {
    app.model
        .masters
        .iter()
        .find(|m| !matches!(m.phase, MasterPhase::Ready))
        .map(|m| m.id)
}

/// The one quiet entry for masters and devices; a dot shows when one needs attention
/// and the entry then opens that master.
pub(crate) fn entry<'a>(app: &App, l: Ctx) -> Element<'a, Message> {
    let needs = attention(app);
    let press = needs.map_or(ConnMsg::Open, ConnMsg::Show);
    let open = Action::icon_only(
        Icon::Server,
        Tip::new("Masters and devices"),
        ActionKind::Ghost,
        ActionState::Enabled(Message::Connection(press)),
    )
    .view(l);
    let dot = needs.map(|_| l.status_dot(l.pal.amber, Control::Dot, false));
    row![open]
        .push(dot)
        .spacing(l.space(Spacing::Xxs))
        .align_y(Center)
        .into()
}

/// Pairing hint or link state, shown only when there is something to say.
pub(crate) fn notice<'a>(app: &'a App, l: Ctx) -> Option<Element<'a, Message>> {
    let p = l.pal;
    let pad = [l.space(Spacing::Sm), l.space(Spacing::Md)];
    if app.no_master() {
        let add = Action::new(
            "Add master…",
            ActionKind::Secondary,
            ActionState::Enabled(crate::app::CommandId::AddMaster.press()),
        )
        .view(l);
        let hint = column![
            l.label("No master connected", Type::Small, p.muted),
            l.label("Connect one to start.", Type::Caption, p.faint),
            add,
        ]
        .spacing(l.space(Spacing::Sm));
        return Some(container(hint).padding(pad).into());
    }
    let status = match &app.link {
        Link::Starting => "Starting hn-code…",
        Link::Down(_) => "hn-code is offline",
        Link::Demo | Link::Live(_) => return None,
    };
    Some(
        container(l.label(status, Type::Small, p.faint))
            .padding(pad)
            .into(),
    )
}
