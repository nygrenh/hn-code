//! Draws and activates the tab entries in the fitted dock.
use crate::prelude::*;

use iced::advanced::text;
use iced::advanced::{Layout, Shell, layout, renderer};
use iced::{Color, Font, Pixels, Rectangle, alignment};
use iced::{Length, Size, Theme, mouse};

use super::super::pane::{Pane, Panes};
use super::Dock;
use super::draw::{fill, outline};
use super::state::{DockState, TabFocus};
use crate::fonts::Paragraphs;
use crate::ui::host::{Custom, Kids, Refs};

/// Largest label size, as a share of the tab height.
const LABEL_SHARE: f32 = 0.6;

impl<M> Dock<'_, M> {
    pub(super) fn activate(&self, st: &mut DockState, pane: Pane, shell: &mut Shell<'_, M>) {
        if st.active == Some(pane) {
            return;
        }
        st.activate(pane);
        shell.publish((self.handlers.activate)(pane));
        shell.invalidate_layout();
    }
}

pub(super) fn focus(st: &mut DockState, pane: Pane) {
    st.tab_focus = Panes::default();
    st.tab_focus[pane] = TabFocus(true);
}

pub(super) fn paint_skin(
    renderer: &mut iced::Renderer,
    area: Rectangle,
    accent: Color,
    selected: bool,
    focused: bool,
) {
    let tint = Color {
        a: if selected { 0.22 } else { 0.08 },
        ..accent
    };
    fill(renderer, area, tint, 4.0);
    if selected || focused {
        outline(renderer, area, accent, if focused { 2.0 } else { 1.0 }, 4.0);
    }
}

pub(super) fn paint_label(
    shaped: &Paragraphs,
    renderer: &mut iced::Renderer,
    area: Rectangle,
    pane: Pane,
    ink: Color,
    label_size: f32,
) {
    let label = if area.width < 94.0 {
        match pane {
            Pane::Conversation => "Chat",
            Pane::Queue => "Queue",
            Pane::Changes => "Changes",
            Pane::Activity => "Activity",
            Pane::Editor => "Editor",
            Pane::Terminal => "Terminal",
        }
    } else {
        pane.title()
    };
    shaped.fill(
        renderer,
        &text::Text {
            content: label,
            bounds: area.size(),
            size: Pixels(label_size.min(area.height * LABEL_SHARE)),
            font: Font::DEFAULT,
            line_height: text::LineHeight::default(),
            align_x: text::Alignment::Center,
            align_y: alignment::Vertical::Center,
            shaping: text::Shaping::Basic,
            wrapping: text::Wrapping::None,
        },
        iced::Point::new(area.center_x(), area.center_y()),
        ink,
        area,
    );
}

/// Baseline tab label for hosts that do not supply a Line component.
pub(super) struct Label(pub(super) Pane);

impl<M> Custom<M> for Label {
    type State = Paragraphs;

    fn state(&self) -> Paragraphs {
        Paragraphs::default()
    }

    fn size(&self, _: Refs<'_, '_, M>) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _: &mut Paragraphs,
        _: Kids<'_, '_, M>,
        _: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn draw(
        &self,
        shaped: &Paragraphs,
        _: Refs<'_, '_, M>,
        renderer: &mut iced::Renderer,
        _: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        shaped.trim();
        paint_label(
            shaped,
            renderer,
            layout.bounds(),
            self.0,
            style.text_color,
            13.0,
        );
    }
}
