//! An actions-first row with a controlled overflow menu.
use crate::prelude::*;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{self, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, mouse};

use crate::app::Message;
use crate::app::layers::{ChoiceMsg, Choices};

use super::action::ActionKey;
use super::{Action, ActionKind, ActionState, Ctx, Line, Spacing, Tip};

pub(crate) struct ActionBar<'a> {
    ctx: Ctx,
    lead: Line<'a>,
    actions: Vec<Action>,
    children: Vec<Element<'a, Message>>,
}

#[derive(Default)]
struct State {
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
        let actions: Vec<_> = actions.into_iter().collect();
        let children = std::iter::once(Self::trigger(ctx, &[]))
            .chain(
                actions
                    .iter()
                    .cloned()
                    .map(|action| action.width(Length::Shrink).view(ctx)),
            )
            .collect();
        Self {
            ctx,
            lead,
            actions,
            children,
        }
    }

    fn trigger(ctx: Ctx, actions: &[Action]) -> Element<'a, Message> {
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

impl Widget<Message, iced::Theme, iced::Renderer> for ActionBar<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        std::iter::once(Tree::new(
            &self.lead as &dyn Widget<Message, iced::Theme, iced::Renderer>,
        ))
        .chain(self.children.iter().map(Tree::new))
        .collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children_custom(
            std::iter::once(&self.lead as &dyn Widget<Message, iced::Theme, iced::Renderer>)
                .chain(self.children.iter().map(Element::as_widget))
                .collect::<Vec<_>>()
                .as_slice(),
            |tree, widget| tree.diff(*widget),
            |widget| Tree::new(*widget),
        );
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        let Some((lead_state, children)) = tree.children.split_first_mut() else {
            return layout::Node::new(Size::ZERO);
        };
        let Some((trigger, actions)) = self.children.split_first_mut() else {
            return layout::Node::new(Size::ZERO);
        };
        let Some((trigger_state, action_states)) = children.split_first_mut() else {
            return layout::Node::new(Size::ZERO);
        };
        let gap = self.ctx.space(Spacing::Sm);
        let width = limits.max().width;
        let height = limits.max().height;
        let natural = layout::Limits::new(Size::ZERO, Size::new(f32::INFINITY, height));
        let trigger_node = trigger
            .as_widget_mut()
            .layout(trigger_state, renderer, &natural);
        state.natural_trigger = trigger_node.size().width;
        let mut nodes: Vec<_> = actions
            .iter_mut()
            .zip(action_states.iter_mut())
            .map(|(action, state)| action.as_widget_mut().layout(state, renderer, &natural))
            .collect();
        #[cfg(test)]
        {
            state.natural_actions = nodes.iter().map(|node| node.size().width).collect();
        }
        let total_width = sum_width(&nodes, gap);
        let mut trigger_node = None;
        let mut action_width = total_width;
        if total_width > width {
            let mut used = state.natural_trigger;
            let visible = nodes
                .iter()
                .take_while(|node| {
                    used += gap + node.size().width;
                    used <= width
                })
                .count();
            nodes.truncate(visible);
            let overflow = self.actions.get(visible..).unwrap_or_default();
            *trigger = Self::trigger(self.ctx, overflow);
            let hidden: Vec<_> = overflow.iter().map(Action::overflow_key).collect();
            if hidden == state.hidden {
                trigger_state.diff(trigger.as_widget());
            } else {
                *trigger_state = Tree::new(trigger.as_widget());
                state.hidden = hidden;
            }
            let room = layout::Limits::new(Size::ZERO, Size::new(width, height));
            let node = trigger
                .as_widget_mut()
                .layout(trigger_state, renderer, &room);
            action_width =
                sum_width(&nodes, gap) + node.size().width + if visible == 0 { 0.0 } else { gap };
            trigger_node = Some(node);
        } else if !state.hidden.is_empty() {
            state.hidden.clear();
            *trigger_state = Tree::new(trigger.as_widget());
        }

        let action_count = nodes.len();
        if let Some(node) = trigger_node {
            nodes.push(node);
        }
        let lead_gap = if nodes.is_empty() || !self.lead.has_text() {
            0.0
        } else {
            gap
        };
        let lead_room = (width - action_width - lead_gap).max(0.0);
        let lead = self.lead.layout(
            lead_state,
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
        for slot in state.active.iter().copied() {
            if let Some(index) = slot.checked_sub(1)
                && index >= action_count
                && let (Some(widget), Some(tree)) =
                    (actions.get(index), action_states.get_mut(index))
            {
                *tree = Tree::new(widget.as_widget());
            }
        }
        state.active.clear();
        // These are slots in children, which starts with the trigger during routing.
        state.active.extend(1..=action_count);
        if !state.hidden.is_empty() {
            state.active.push(0);
        }
        layout::Node::with_children(size, layout_children)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let Some((lead, states)) = tree.children.split_first() else {
            return;
        };
        let mut layouts = layout.children();
        if let Some(bounds) = layouts.next() {
            self.lead
                .draw(lead, renderer, theme, style, bounds, cursor, viewport);
        }
        let active = &tree.state.downcast_ref::<State>().active;
        for (index, bounds) in active.iter().copied().zip(layouts) {
            if let (Some(widget), Some(state)) = (self.children.get(index), states.get(index)) {
                widget
                    .as_widget()
                    .draw(state, renderer, theme, style, bounds, cursor, viewport);
            }
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let Some((lead_tree, states)) = tree.children.split_first_mut() else {
            return;
        };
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
            for (index, bounds) in state.active.iter().copied().zip(layouts.iter().copied()) {
                if index == 0 {
                    probe.trigger = Some(bounds.bounds());
                } else {
                    probe.actions.push(bounds.bounds());
                }
            }
            operation.custom(None, layout.bounds(), &mut probe);
        }

        operation.traverse(&mut |operation| {
            self.lead.operate(lead_tree, lead, renderer, operation);
            for (index, bounds) in state.active.iter().copied().zip(layouts.iter().copied()) {
                if let (Some(widget), Some(state)) =
                    (self.children.get_mut(index), states.get_mut(index))
                {
                    widget
                        .as_widget_mut()
                        .operate(state, bounds, renderer, operation);
                }
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let Some((lead, states)) = tree.children.split_first_mut() else {
            return;
        };
        let mut layouts = layout.children();
        if let Some(bounds) = layouts.next() {
            self.lead.update(
                lead, event, bounds, cursor, renderer, clipboard, shell, viewport,
            );
        }
        for (index, bounds) in tree
            .state
            .downcast_ref::<State>()
            .active
            .iter()
            .copied()
            .zip(layouts)
        {
            if let (Some(widget), Some(state)) =
                (self.children.get_mut(index), states.get_mut(index))
            {
                widget.as_widget_mut().update(
                    state, event, bounds, cursor, renderer, clipboard, shell, viewport,
                );
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        tree.state
            .downcast_ref::<State>()
            .active
            .iter()
            .copied()
            .zip(layout.children().skip(1))
            .filter_map(|(index, bounds)| {
                Some(self.children.get(index)?.as_widget().mouse_interaction(
                    tree.children.get(index + 1)?,
                    bounds,
                    cursor,
                    viewport,
                    renderer,
                ))
            })
            .max()
            .unwrap_or(mouse::Interaction::None)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        let (lead_tree, states) = tree.children.split_first_mut()?;
        let mut layouts = layout.children();
        let lead = self
            .lead
            .overlay(lead_tree, layouts.next()?, renderer, viewport, translation);
        let layouts: Vec<_> = layouts.collect();
        let active = &tree.state.downcast_ref::<State>().active;
        let mut layers: Vec<_> = lead.into_iter().collect();
        for (index, (widget, state)) in self.children.iter_mut().zip(states).enumerate() {
            if let Some(bounds) = active
                .iter()
                .copied()
                .zip(layouts.iter().copied())
                .find_map(|(slot, bounds)| (slot == index).then_some(bounds))
                && let Some(child) =
                    widget
                        .as_widget_mut()
                        .overlay(state, bounds, renderer, viewport, translation)
            {
                layers.push(child);
            }
        }
        (!layers.is_empty()).then(|| overlay::Group::with_children(layers).overlay())
    }
}

impl<'a> From<ActionBar<'a>> for Element<'a, Message> {
    fn from(bar: ActionBar<'a>) -> Self {
        Self::new(bar)
    }
}

fn sum_width(nodes: &[layout::Node], gap: f32) -> f32 {
    nodes.iter().enumerate().fold(0.0, |width, (index, node)| {
        width + node.size().width + if index == 0 { 0.0 } else { gap }
    })
}
