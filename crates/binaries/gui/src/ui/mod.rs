//! Small shared view helpers and the per-frame look.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::text;
use iced::{Color, Font, Padding};

use crate::theme::Type;

pub(crate) use crate::theme::Spacing;
pub(crate) use action::{
    Action, ActionKind, ActionState, Tip, TipPosition, contrast, focus_control, focus_step,
    icon_button,
};
#[cfg(test)]
pub(crate) use action::{focus_control_operation, focus_operation};
pub(crate) use approval::ApprovalCard;
pub(crate) use bar::ActionBar;
#[cfg(test)]
pub(crate) use bar::BarMeasure;
pub(crate) use bubble::{BubbleAction, bubble};
pub(crate) use callout::Callout;
pub(crate) use chip::{Chip, badge};
pub(crate) use choice_row::{ChoiceRow, Mark};
pub(crate) use code_block::CodeBlock;
pub(crate) use ctx::{Ctx, SizeClass};
pub(crate) use diff_view::DiffView;
pub(crate) use feedback::{EmptyState, notice, toast};
pub(crate) use folder::{FolderBrowser, FolderEntry, FolderListing};
pub(crate) use inputs::{
    Choice, Editor, EditorHeight, EditorState, Field, FieldState, Submit, SwitchState, choice,
    select, select_chip, switch,
};
pub(crate) use keyed::keyed_column;
pub(crate) use line::Line;
pub(crate) use logo::Logo;
pub(crate) use look::Look;
pub(crate) use markdown::{markdown, markdown_hugging, openable};
pub(crate) use menu::Menu;
pub(crate) use pane_header::PaneHeader;
#[cfg(test)]
pub(crate) use panel::{BODY_ID, FOOTER_ID, HEADER_ID, PANEL_ID};
pub(crate) use panel::{ListRow, Modal, ModalSize};
pub(crate) use popover::{Popover, Side};
pub(crate) use problem::Problem;
pub(crate) use reveal::{Reveal, Slot};
pub(crate) use shadow::{paint as paint_shadow, shadowed};
pub(crate) use spot::Spot;
pub(crate) use structure::{Scroll, section};
pub(crate) use swatch::{Swatch, swatches};
pub(crate) use thought::Thought;
pub(crate) use tone::Tone;
pub(crate) use tool_row::{ToolResult, ToolRow};

mod action;
mod approval;
mod bar;
mod bubble;
mod callout;
mod chip;
mod choice_row;
mod code_block;
mod ctx;
mod diff_view;
mod feedback;
mod folder;
pub(crate) mod host;
mod inputs;
mod keyed;
mod line;
mod logo;
mod look;
mod markdown;
mod menu;
mod pane_header;
mod panel;
mod popover;
mod pressable;
mod problem;
mod reveal;
pub(crate) mod shadow;
mod spot;
mod structure;
mod surface;
mod swatch;
mod thought;
mod tone;
mod tool_row;

/// Monospace face.
pub(crate) const MONO: Font = Font::MONOSPACE;
/// Semibold default face.
pub(crate) const SEMIBOLD: Font = Font {
    weight: iced::font::Weight::Semibold,
    ..Font::DEFAULT
};
/// Medium default face.
pub(crate) const MEDIUM: Font = Font {
    weight: iced::font::Weight::Medium,
    ..Font::DEFAULT
};

/// Padding from four sides.
pub(crate) const fn pad(top: f32, right: f32, bottom: f32, left: f32) -> Padding {
    Padding {
        top,
        right,
        bottom,
        left,
    }
}

pub(crate) fn para<'a>(
    ctx: Ctx,
    text: impl text::IntoFragment<'a>,
    t: Type,
    color: Color,
) -> text::Text<'a> {
    ctx.label(text, t, color)
}

pub(crate) fn mono_para<'a>(
    ctx: Ctx,
    text: impl text::IntoFragment<'a>,
    t: Type,
    color: Color,
) -> text::Text<'a> {
    ctx.mono(text, t, color)
}
