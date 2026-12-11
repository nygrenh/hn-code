//! Per-master connection indicators and the no-master empty state.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use client_state::view::MasterPhase;
use iced::widget::{Space, column, container};
use iced::{Color, Element};

use crate::app::{App, Link, Message};
use crate::connection::ConnMsg;
use crate::icons::Icon;
use crate::model::MasterRow;
use crate::theme::Pal;
use crate::ui::{Action, ActionBar, ActionKind, ActionState, Ctx, Line, ListRow, Tip};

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

fn master<'a>(l: Ctx, m: &'a MasterRow) -> Element<'a, Message> {
    let (color, _) = phase_tone(l.pal, m.phase);
    let open = Action::icon_only(
        Icon::Sliders,
        Tip::new("Manage master"),
        ActionKind::Ghost,
        ActionState::Enabled(Message::Connection(ConnMsg::Show(m.id))),
    );
    let body = ListRow::new(l, client_present::master_name(&m.label), [open])
        .status(crate::model::master_status(m), color);
    crate::app::layers::item_gate(body.into(), format!("sidebar-master:{}", m.id))
}

/// The MASTERS section; the pairing hint when the runtime has none.
pub(crate) fn view<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    let p = l.pal;
    let manage = Action::new(
        "Manage",
        ActionKind::Ghost,
        ActionState::Enabled(Message::Connection(ConnMsg::Open)),
    );
    let header = ActionBar::new(l, Line::new(l, "Masters"), [manage]);
    let mut col = column![header].spacing(Spacing::Xs.pixels());
    if app.no_master() {
        let add = Action::new(
            "Add master…",
            ActionKind::Secondary,
            ActionState::Enabled(crate::app::CommandId::AddMaster.press()),
        )
        .view(l);
        let hint = column![
            l.label("No master connected", 12.5, p.muted),
            l.label("Connect one to start.", 11.5, p.faint),
            add,
        ]
        .spacing(Spacing::Sm.pixels());
        return col
            .push(container(hint).padding([Spacing::Sm.pixels(), Spacing::Md.pixels()]))
            .into();
    }
    let status = match &app.link {
        Link::Starting => Some("Starting hn-code…"),
        Link::Down(_) => Some("hn-code is offline"),
        Link::Demo | Link::Live(_) => None,
    };
    if let Some(status) = status {
        col = col.push(
            container(l.label(status, 12.0, p.faint))
                .padding([Spacing::Sm.pixels(), Spacing::Md.pixels()]),
        );
    }
    for m in &app.model.masters {
        col = col.push(master(l, m));
    }
    col.push(Space::new().height(4)).into()
}
