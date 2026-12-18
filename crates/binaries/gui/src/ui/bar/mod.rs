//! An actions-first row with a controlled overflow menu.
use crate::prelude::*;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget;
use iced::advanced::{Clipboard, Shell, overlay};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, mouse};

use crate::app::Message;
use crate::app::layers::{ChoiceMsg, Choices};

use super::action::ActionKey;
use super::host::{Custom, Kids, Refs, host};
use super::{Action, ActionKind, ActionState, Ctx, Line, Spacing, Tip};
use crate::theme::Type;

pub(crate) struct ActionBar<'a> {
    bar: Bar,
    lead: Line<'a>,
}

/// The host's children are the lead, the overflow trigger, then the actions.
struct Bar {
    ctx: Ctx,
    actions: Vec<Action>,
    has_lead: bool,
}

#[derive(Default)]
pub(crate) struct State {
    // Indices into elements after the lead. Slot 0 is the trigger.
    active: Vec<usize>,
    hidden: Vec<ActionKey>,
    natural_trigger: f32,
    #[cfg(test)]
    natural_actions: Vec<f32>,
}

#[cfg(test)]
#[derive(Clone, Debug)]
pub(crate) struct BarMeasure {
    pub(crate) lead: Rectangle,
    pub(crate) actions: Vec<Rectangle>,
    pub(crate) trigger: Option<Rectangle>,
    pub(crate) natural_trigger: f32,
    pub(crate) natural_actions: Vec<f32>,
    pub(crate) hidden: usize,
    pub(crate) total: usize,
}

impl<'a> ActionBar<'a> {
    pub(crate) fn new(ctx: Ctx, lead: Line<'a>, actions: impl IntoIterator<Item = Action>) -> Self {
        Self {
            bar: Bar {
                ctx,
                actions: actions.into_iter().collect(),
                has_lead: lead.has_text(),
            },
            lead,
        }
    }
}

impl<'a> From<ActionBar<'a>> for Element<'a, Message> {
    fn from(bar: ActionBar<'a>) -> Self {
        let ctx = bar.bar.ctx;
        let children = [bar.lead.into(), Bar::trigger(ctx, &[])]
            .into_iter()
            .chain(
                bar.bar
                    .actions
                    .iter()
                    .cloned()
                    .map(|action| action.width(Length::Shrink).view(ctx)),
            )
            .collect();
        host(bar.bar, children)
    }
}

impl Bar {
    fn trigger<'a>(ctx: Ctx, actions: &[Action]) -> Element<'a, Message> {
        let menu = Choices::new(
            "More actions",
            actions.iter().map(Action::menu_entry).collect(),
            0,
        );
        Action::new(
            "…",
            ActionKind::Secondary,
            ActionState::Enabled(Message::Choices(ChoiceMsg::Open(Box::new(menu)))),
        )
        .tip(Tip::new("More actions"))
        .view(ctx)
    }
}

/// The lead keeps this many body-text sizes of width before actions move to the menu.
const LEAD_MIN_EM: f32 = 8.0;

const LEAD: usize = 0;
const TRIGGER: usize = 1;

/// The child behind a slot of [`State::active`]; slot 0 is the trigger.
const fn child_of(slot: usize) -> usize {
    TRIGGER + slot
}

impl Custom<Message> for Bar {
    type State = State;

    fn state(&self) -> State {
        State::default()
    }

    fn size(&self, _: Refs<'_, '_, Message>) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        state: &mut State,
        mut children: Kids<'_, '_, Message>,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let gap = self.ctx.space(Spacing::Sm);
        let width = limits.max().width;
        let height = limits.max().height;
        let natural = layout::Limits::new(Size::ZERO, Size::new(f32::INFINITY, height));
        let Some(mut trigger) = children.get(TRIGGER) else {
            return layout::Node::new(Size::ZERO);
        };
        state.natural_trigger = trigger.layout(renderer, &natural).size().width;
        let mut nodes: Vec<_> = children
            .iter_mut()
            .skip(TRIGGER + 1)
            .map(|mut action| action.layout(renderer, &natural))
            .collect();
        #[cfg(test)]
        {
            state.natural_actions = nodes.iter().map(|node| node.size().width).collect();
        }
        let total_width = sum_width(&nodes, gap);
        // The lead outranks the actions down to a readable width.
        let reserve = if self.has_lead {
            let natural_lead = children
                .get(LEAD)
                .map_or(0.0, |mut lead| lead.layout(renderer, &natural).size().width);
            natural_lead.min(self.ctx.text_size(Type::Body) * LEAD_MIN_EM) + gap
        } else {
            0.0
        };
        let budget = (width - reserve).max(0.0);
        let mut trigger_node = None;
        let mut action_width = total_width;
        if total_width > budget {
            let mut used = state.natural_trigger;
            let visible = nodes
                .iter()
                .take_while(|node| {
                    used += gap + node.size().width;
                    used <= budget
                })
                .count();
            nodes.truncate(visible);
            let overflow = self.actions.get(visible..).unwrap_or_default();
            let hidden: Vec<_> = overflow.iter().map(Action::overflow_key).collect();
            let Some(mut trigger) = children.get(TRIGGER) else {
                return layout::Node::new(Size::ZERO);
            };
            trigger.replace(Self::trigger(self.ctx, overflow));
            if hidden != state.hidden {
                trigger.reset();
                state.hidden = hidden;
            }
            let room = layout::Limits::new(Size::ZERO, Size::new(width, height));
            let node = trigger.layout(renderer, &room);
            action_width =
                sum_width(&nodes, gap) + node.size().width + if visible == 0 { 0.0 } else { gap };
            trigger_node = Some(node);
        } else if !state.hidden.is_empty() {
            state.hidden.clear();
            if let Some(mut trigger) = children.get(TRIGGER) {
                trigger.reset();
            }
        }

        let action_count = nodes.len();
        if let Some(node) = trigger_node {
            nodes.push(node);
        }
        let lead_gap = if nodes.is_empty() || !self.has_lead {
            0.0
        } else {
            gap
        };
        let lead_room = (width - action_width - lead_gap).max(0.0);
        let Some(mut lead) = children.get(LEAD) else {
            return layout::Node::new(Size::ZERO);
        };
        let lead = lead.layout(
            renderer,
            &layout::Limits::new(Size::ZERO, Size::new(lead_room, height)),
        );
        let intrinsic = Size::new(
            lead.size().width + lead_gap + action_width,
            nodes
                .iter()
                .map(|node| node.size().height)
                .fold(lead.size().height, f32::max),
        );
        let size = limits.resolve(Length::Fill, Length::Shrink, intrinsic);
        let lead_y = (size.height - lead.size().height).max(0.0) * 0.5;
        let mut x = (size.width - action_width).max(0.0);
        let mut layout_children = vec![lead.move_to(Point::new(0.0, lead_y))];
        layout_children.extend(nodes.into_iter().map(|node| {
            let bounds = node.size();
            let moved = node.move_to(Point::new(x, (size.height - bounds.height).max(0.0) * 0.5));
            x += bounds.width + gap;
            moved
        }));
        // Actions that just overflowed forget their press and focus.
        for slot in state.active.iter().copied() {
            if slot > action_count
                && let Some(mut action) = children.get(child_of(slot))
            {
                action.reset();
            }
        }
        state.active.clear();
        state.active.extend(1..=action_count);
        if !state.hidden.is_empty() {
            state.active.push(0);
        }
        layout::Node::with_children(size, layout_children)
    }

    fn draw(
        &self,
        state: &State,
        children: Refs<'_, '_, Message>,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let mut layouts = layout.children();
        if let (Some(lead), Some(bounds)) = (children.get(LEAD), layouts.next()) {
            lead.draw(renderer, theme, style, bounds, cursor, viewport);
        }
        for (slot, bounds) in state.active.iter().copied().zip(layouts) {
            if let Some(child) = children.get(child_of(slot)) {
                child.draw(renderer, theme, style, bounds, cursor, viewport);
            }
        }
    }

    fn operate(
        &mut self,
        state: &mut State,
        mut children: Kids<'_, '_, Message>,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        let mut layouts = layout.children();
        let Some(lead) = layouts.next() else { return };
        let layouts: Vec<_> = layouts.collect();

        #[cfg(test)]
        {
            let mut probe = BarMeasure {
                lead: lead.bounds(),
                actions: Vec::new(),
                trigger: None,
                natural_trigger: state.natural_trigger,
                natural_actions: state.natural_actions.clone(),
                hidden: state.hidden.len(),
                total: self.actions.len(),
            };
            for (slot, bounds) in state.active.iter().copied().zip(layouts.iter().copied()) {
                if slot == 0 {
                    probe.trigger = Some(bounds.bounds());
                } else {
                    probe.actions.push(bounds.bounds());
                }
            }
            operation.custom(None, layout.bounds(), &mut probe);
        }

        operation.traverse(&mut |operation| {
            if let Some(mut child) = children.get(LEAD) {
                child.operate(lead, renderer, operation);
            }
            for (slot, bounds) in state.active.iter().copied().zip(layouts.iter().copied()) {
                if let Some(mut child) = children.get(child_of(slot)) {
                    child.operate(bounds, renderer, operation);
                }
            }
        });
    }

    fn update(
        &mut self,
        state: &mut State,
        mut children: Kids<'_, '_, Message>,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let slots = std::iter::once(LEAD).chain(state.active.iter().map(|slot| child_of(*slot)));
        for (index, bounds) in slots.zip(layout.children()) {
            if let Some(mut child) = children.get(index) {
                child.update(event, bounds, cursor, renderer, clipboard, shell, viewport);
            }
        }
    }

    fn mouse_interaction(
        &self,
        state: &State,
        children: Refs<'_, '_, Message>,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        state
            .active
            .iter()
            .zip(layout.children().skip(1))
            .filter_map(|(slot, bounds)| {
                Some(
                    children
                        .get(child_of(*slot))?
                        .mouse_interaction(bounds, cursor, viewport, renderer),
                )
            })
            .max()
            .unwrap_or(mouse::Interaction::None)
    }

    fn overlay<'b>(
        &'b mut self,
        state: &'b mut State,
        children: Kids<'b, '_, Message>,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        let mut layouts = layout.children();
        let lead = layouts.next()?;
        let layouts: Vec<_> = layouts.collect();
        let layers: Vec<_> = children
            .into_iter()
            .enumerate()
            .filter_map(|(index, child)| {
                let bounds = if index == LEAD {
                    Some(lead)
                } else {
                    state
                        .active
                        .iter()
                        .zip(&layouts)
                        .find_map(|(slot, bounds)| (child_of(*slot) == index).then_some(*bounds))
                };
                child.overlay(bounds?, renderer, viewport, translation)
            })
            .collect();
        (!layers.is_empty()).then(|| overlay::Group::with_children(layers).overlay())
    }
}

fn sum_width(nodes: &[layout::Node], gap: f32) -> f32 {
    nodes.iter().enumerate().fold(0.0, |width, (index, node)| {
        width + node.size().width + if index == 0 { 0.0 } else { gap }
    })
}
