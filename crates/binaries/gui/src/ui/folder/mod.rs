//! A folder chooser over listings the caller supplies; it reads nothing itself.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use iced::widget::{column, row};
use iced::{Center, Element, Length};

use crate::app::Message;
use crate::icons::Icon;
use crate::theme::{Control, Type};

use super::{
    Action, ActionKind, ActionState, ChoiceRow, Ctx, Field, FieldState, Mark, Scroll, Spacing, Tip,
    para,
};

/// Rows visible before the list scrolls.
const VISIBLE_ROWS: u8 = 7;

pub(crate) struct FolderEntry {
    pub(crate) name: String,
    /// A fact such as the Git branch.
    pub(crate) meta: String,
    pub(crate) selected: bool,
    pub(crate) press: Message,
}

pub(crate) enum FolderListing {
    Entries(Vec<FolderEntry>),
    Loading,
    Failed(Wording),
}

pub(crate) struct FolderBrowser<'a> {
    path: String,
    on_path: Box<dyn Fn(String) -> Message + 'a>,
    listing: FolderListing,
    up: Option<Message>,
}

impl<'a> FolderBrowser<'a> {
    pub(crate) fn new(
        path: impl Into<String>,
        on_path: impl Fn(String) -> Message + 'a,
        listing: FolderListing,
    ) -> Self {
        Self {
            path: path.into(),
            on_path: Box::new(on_path),
            listing,
            up: None,
        }
    }

    /// Goes to the parent folder.
    pub(crate) fn up(mut self, up: Message) -> Self {
        self.up = Some(up);
        self
    }

    pub(crate) fn view(self, ctx: Ctx) -> Element<'a, Message> {
        let p = ctx.pal;
        let field = Field::new(
            ctx,
            "Folder path",
            "Type a folder path",
            self.path,
            FieldState::Editable(self.on_path),
        )
        .quiet();
        let mut path = row![Element::from(field)]
            .spacing(ctx.space(Spacing::Sm))
            .align_y(Center);
        if let Some(up) = self.up {
            path = path.push(
                Action::icon_only(
                    Icon::ArrowUp,
                    Tip::new("Parent folder"),
                    ActionKind::Secondary,
                    ActionState::Enabled(up),
                )
                .view(ctx),
            );
        }
        let note = |text: String, color| {
            Element::from(para(ctx, text, Type::Small, color).width(Length::Fill))
        };
        let listing = match self.listing {
            FolderListing::Loading => note("Reading folder…".to_owned(), p.muted),
            FolderListing::Failed(reason) => note(reason.headline.into_owned(), p.red),
            FolderListing::Entries(entries) if entries.is_empty() => {
                note("No folders here".to_owned(), p.muted)
            }
            FolderListing::Entries(entries) => {
                let rows = column(entries.into_iter().map(|entry| {
                    ChoiceRow::new(
                        entry.name,
                        Mark::Tick(entry.selected),
                        ActionState::Enabled(entry.press),
                    )
                    .icon(Icon::Folder)
                    .meta(entry.meta)
                    .view(ctx)
                }))
                .spacing(ctx.space(Spacing::Xxs))
                .width(Length::Fill);
                Scroll::new(ctx, rows)
                    .max_height(ctx.control(Control::Lg) * f32::from(VISIBLE_ROWS))
                    .into()
            }
        };
        column![path, listing]
            .spacing(ctx.space(Spacing::Md))
            .width(Length::Fill)
            .into()
    }
}
