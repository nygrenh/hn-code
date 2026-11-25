//! First-launch choices before the normal invite form.
use crate::prelude::*;

use iced::Element;
use iced::widget::column;

use crate::app::Message;
use crate::ui::Look;

use super::action;
use crate::connection::{ConnMsg, Connections};

pub(super) fn choices(l: Look, c: &Connections) -> Element<'_, Message> {
    let busy = c.starting_local || c.pairing.is_some();
    column![
        l.label("Set up your first connection", 18.0, l.pal.text),
        l.label(
            "A master runs your sessions and stores your model credentials.",
            13.0,
            l.pal.muted
        ),
        action(
            l,
            "Start a local master",
            (!busy).then_some(ConnMsg::StartLocal)
        ),
        l.label(
            "Runs in the background on this computer, including after Tau closes.",
            12.0,
            l.pal.muted
        ),
        l.label(
            c.local_data_dir.as_ref().map_or_else(
                || "Set TAU_DATA_DIR to choose local storage and logs.".to_owned(),
                |dir| format!(
                    "Local data: {} · logs are in its logs directory",
                    dir.display()
                ),
            ),
            12.0,
            l.pal.muted
        ),
        action(
            l,
            "Connect to an existing master",
            (!busy).then_some(ConnMsg::SetupConnect)
        ),
        l.label(
            "Paste a connection link from a master or another connected device.",
            12.0,
            l.pal.muted
        ),
        l.label(
            if busy {
                "Setting up your connection…"
            } else {
                "You can add more connections later in Masters."
            },
            12.0,
            l.pal.faint
        ),
    ]
    .spacing(14)
    .into()
}
