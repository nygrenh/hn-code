//! The palette overlay and its top-bar hint.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use iced::widget::{Space, column, container, mouse_area};
use iced::{Element, Fill, Length};

use crate::anim::standard;
use crate::app::{App, Message};
use crate::icons::Icon;
use crate::ui::{
    Action, ActionKind, ActionState, Ctx, Field, FieldState, Line, Modal, ModalSize, Scroll, Tip,
};

use super::{Entry, HEADER_H, INPUT_ID, LIST_ID, LIST_PAD, Lead, PaletteMsg, ROW_H, RowKind, rows};

fn msg(m: PaletteMsg) -> Message {
    Message::Palette(m)
}

fn item<'a>(ctx: Ctx, entry: &Entry, selected: bool, index: usize) -> Element<'a, Message> {
    let mut title = entry.title.clone();
    if let Lead::Dot(status) = entry.lead {
        let wording = client_present::session_status(status);
        title = format!("{title} · {}", wording.headline);
    }
    if !entry.hint.is_empty() {
        title = format!("{title} · {}", entry.hint);
    }
    let mut go = Action::new(
        title,
        ActionKind::Ghost,
        ActionState::Enabled(msg(PaletteMsg::Run(index))),
    )
    .id(format!("palette:{:?}", entry.cmd))
    .selected(selected)
    .width(Fill);
    if let Lead::Icon(icon) = entry.lead {
        go = go.icon(icon);
    }
    if !entry.detail.trim().is_empty() {
        go = go.tip(Tip::new(entry.detail.clone()));
    }
    mouse_area(go.view(ctx))
        .on_move(move |_| msg(PaletteMsg::Hover(index)))
        .into()
}

/// The open palette over a dimmed scrim.
pub(crate) fn view<'a>(app: &'a App, ctx: Ctx) -> Element<'a, Message> {
    let Some(state) = app.layers.palette() else {
        return Space::new().into();
    };
    let ctx = ctx.with_look(ctx.look.faded(state.fade.value_at(ctx.now, standard)));
    let input = Field::new(
        ctx,
        "Search sessions and commands",
        "Search sessions and commands…",
        &state.query,
        FieldState::Editable(Box::new(|text| msg(PaletteMsg::Query(text)))),
    )
    .id(INPUT_ID)
    .on_submit(msg(PaletteMsg::Submit))
    .quiet();
    let (entries, hits) = app.palette_hits();
    let (rows, total) = rows(&hits);
    let list: Element<'a, Message> = if hits.is_empty() {
        crate::ui::para(
            ctx,
            format!("No results for “{}”", state.query.trim()),
            Type::Body,
            ctx.pal.muted,
        )
        .into()
    } else {
        let items = rows.iter().filter_map(|row| match row.kind {
            RowKind::Header(section) => Some(
                container(
                    Line::new(ctx, section.name())
                        .size(Type::Caption)
                        .color(ctx.pal.muted),
                )
                .height(HEADER_H)
                .center_y(HEADER_H)
                .into(),
            ),
            RowKind::Item(i) => Some(
                container(item(
                    ctx,
                    entries.get(hits.get(i)?.entry)?,
                    state.sel == i,
                    i,
                ))
                .height(ROW_H)
                .center_y(ROW_H)
                .into(),
            ),
        });
        let height = super::list_height(total, ctx.size, app.viewport.height);
        Scroll::new(
            ctx,
            column![
                Space::new().height(LIST_PAD),
                column(items),
                Space::new().height(LIST_PAD)
            ],
        )
        .id(LIST_ID)
        .on_scroll(|viewport| msg(PaletteMsg::Scroll(viewport.absolute_offset().y)))
        .height(Length::Fixed(height))
        .into()
    };
    let close = msg(PaletteMsg::Close);
    Modal::new(
        ctx,
        "Command palette",
        ModalSize::Medium,
        column![input, list].spacing(ctx.space(Spacing::Sm)),
        [Action::new(
            "Close",
            ActionKind::Ghost,
            ActionState::Enabled(close.clone()),
        )],
        Some(close),
    )
    .into()
}
