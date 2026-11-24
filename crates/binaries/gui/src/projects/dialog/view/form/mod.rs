//! The register form under the project list.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Space, button, column, pick_list, row, text_input};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::model::MasterRow;
use crate::theme;
use crate::ui::{Look, SEMIBOLD};

use super::super::{Dialog, DialogMsg, MasterChoice};
use super::msg;

fn input<'a>(
    l: Look,
    hint: &'a str,
    value: &'a str,
    on: fn(String) -> DialogMsg,
) -> Element<'a, Message> {
    text_input(hint, value)
        .on_input(move |s| msg(on(s)))
        .on_submit(msg(DialogMsg::Register))
        .size(l.ui(13.0))
        .padding([6, 10])
        .style(theme::field(l.pal))
        .into()
}

pub(super) fn form<'a>(app: &'a App, l: Look, dialog: &'a Dialog) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![
        l.label("REGISTER A REPOSITORY", 11.0, p.faint)
            .font(SEMIBOLD)
    ]
    .spacing(8);
    if app.model.masters.len() > 1 {
        let masters: Vec<MasterChoice> = app
            .model
            .masters
            .iter()
            .map(|m: &MasterRow| MasterChoice(m.id, m.label.clone()))
            .collect();
        let selected = dialog
            .master
            .and_then(|id| masters.iter().find(|m| m.0 == id).cloned());
        col = col.push(
            pick_list(masters, selected, |m| msg(DialogMsg::Master(m)))
                .placeholder("Master")
                .text_size(l.ui(13.0))
                .width(Fill),
        );
    }
    col = col
        .push(input(l, "Name", &dialog.name, DialogMsg::Name))
        .push(input(
            l,
            "Absolute repository path on the master",
            &dialog.path,
            DialogMsg::Path,
        ))
        .push(input(
            l,
            "Default branch (detected when empty)",
            &dialog.branch,
            DialogMsg::Branch,
        ));
    let ready = app.sink.is_some() && dialog.mutation(&app.model).is_some();
    let register = button(l.label("Register", 12.5, if ready { p.text } else { p.faint }))
        .padding([5, 12])
        .style(theme::outline(p))
        .on_press_maybe(ready.then(|| msg(DialogMsg::Register)));
    let mut foot = row![].spacing(8).align_y(Center);
    if let Some(note) = &dialog.note {
        foot = foot.push(l.label(note.as_str(), 12.0, p.muted));
    }
    foot = foot.push(Space::new().width(Fill)).push(register);
    col.push(foot).into()
}
