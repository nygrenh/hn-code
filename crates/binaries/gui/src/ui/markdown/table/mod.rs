//! Tables as rows of wrapping cells.
use crate::prelude::*;

use iced::alignment::Horizontal;
use iced::widget::{column, container, row};
use iced::{Color, Element, Length};

use crate::app::Message;
use crate::theme::{self, HAIRLINE, Radius, Type};

use super::super::{Ctx, SEMIBOLD, Spacing};
use super::parse::{Align, Run, Table};
use super::{Lend, rich};

/// Bounds of a column's share of the width, in characters.
const SHARE: (usize, usize) = (4, 40);

/// Column shares from the longest cell of each.
fn shares(table: &Table) -> Vec<u16> {
    let mut shares = vec![SHARE.0; table.header.len()];
    for cells in std::iter::once(&table.header).chain(&table.rows) {
        for (share, cell) in shares.iter_mut().zip(cells) {
            let chars = cell
                .iter()
                .flat_map(|run| run.text.chars())
                .take(SHARE.1)
                .count();
            *share = (*share).max(chars);
        }
    }
    shares
        .into_iter()
        .map(|share| u16::try_from(share).unwrap_or(1))
        .collect()
}

fn line<'d, 'a>(
    ctx: Ctx,
    cells: &'d [Vec<Run>],
    shares: &[u16],
    align: &[Align],
    size: Type,
    color: Color,
    (header, lend): (bool, Lend<'d, 'a>),
) -> Element<'a, Message> {
    let font = if header {
        SEMIBOLD
    } else {
        iced::Font::DEFAULT
    };
    let cells = cells
        .iter()
        .zip(shares)
        .enumerate()
        .map(|(column, (cell, share))| {
            let align = match align.get(column).copied().unwrap_or_default() {
                Align::Start => Horizontal::Left,
                Align::Center => Horizontal::Center,
                Align::End => Horizontal::Right,
            };
            let text = rich(ctx, cell, size, color, font, (align, Length::Fill), lend);
            container(text)
                .width(Length::FillPortion(*share))
                .padding([ctx.space(Spacing::Sm), ctx.space(Spacing::Md)])
                .into()
        });
    row(cells).into()
}

fn divider<'a>(ctx: Ctx) -> Element<'a, Message> {
    container(column![])
        .width(Length::Fill)
        .height(HAIRLINE)
        .style(theme::flat(ctx.pal.border))
        .into()
}

pub(super) fn view<'d, 'a>(
    ctx: Ctx,
    table: &'d Table,
    size: Type,
    color: Color,
    lend: Lend<'d, 'a>,
) -> Element<'a, Message> {
    let shares = shares(table);
    let mut lines = column![line(
        ctx,
        &table.header,
        &shares,
        &table.align,
        size,
        color,
        (true, lend)
    )];
    for cells in &table.rows {
        lines = lines.push(divider(ctx)).push(line(
            ctx,
            cells,
            &shares,
            &table.align,
            size,
            color,
            (false, lend),
        ));
    }
    container(lines)
        .width(Length::Fill)
        .padding(HAIRLINE)
        .style(theme::bordered(
            ctx.pal,
            iced::Color::TRANSPARENT,
            ctx.radius(Radius::Md),
        ))
        .into()
}
