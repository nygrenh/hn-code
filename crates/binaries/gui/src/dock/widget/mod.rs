//! The iced shell: translates events into drag inputs, runs the resulting effects, and draws.
//! No layout or drop policy lives here.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{self, Tree as WidgetTree, tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay};
use iced::{Color, Element, Event, Length, Point, Rectangle, Size, Vector, mouse};

use super::drag::{Ctx, Drag, Effect, Input};
use super::geom::{Geo, openness, place};
use super::pane::{Pane, Panes};
use super::params::Params;
use super::spring::{self, Springs};
use super::target::{PREVIEW_ID, Target, apply};
use super::tree::{Node, SplitId};

use state::DockState;

mod draw;
mod events;
mod state;

/// Height of the pane title bar that starts a drag.
const TITLE_H: f32 = 36.0;

/// What the dock shows.
#[derive(Clone, Debug)]
pub(crate) struct DockView {
    /// The committed layout.
    pub(crate) tree: Node,
    /// Bumped whenever the app commits a new tree.
    pub(crate) version: u64,
    /// Which panes are on screen.
    pub(crate) shown: Panes<bool>,
    /// Drag feedback colour.
    pub(crate) accent: Color,
}

/// Messages the dock publishes.
pub(crate) struct Handlers<'a, M> {
    /// A divider moved: split and its new ratio.
    pub(crate) resize: Box<dyn Fn(SplitId, f32) -> M + 'a>,
    /// A pane was dropped on a target.
    pub(crate) drop: Box<dyn Fn(Pane, Target) -> M + 'a>,
    /// A pane was clicked.
    pub(crate) activate: Box<dyn Fn(Pane) -> M + 'a>,
}

/// The tiling dock widget.
pub(crate) struct Dock<'a, M> {
    view: DockView,
    children: Vec<Element<'a, M>>,
    spacing: f32,
    min: f32,
    params: Params,
    handlers: Handlers<'a, M>,
}

impl<M> std::fmt::Debug for Handlers<'_, M> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Handlers")
    }
}

impl<M> std::fmt::Debug for Dock<'_, M> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Dock")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

impl<'a, M> Dock<'a, M> {
    /// A dock showing `panes` arranged by `view`.
    pub(crate) fn new(
        view: DockView,
        panes: Panes<Element<'a, M>>,
        handlers: Handlers<'a, M>,
    ) -> Self {
        Self {
            view,
            children: panes.into_values().into(),
            spacing: 8.0,
            min: 200.0,
            params: Params::DEFAULT,
            handlers,
        }
    }

    fn layout_of<'s>(&'s self, st: &'s DockState) -> &'s Node {
        st.preview.as_ref().unwrap_or(&self.view.tree)
    }

    /// Where every pane is headed, relative to the dock's origin.
    fn target_geo(&self, st: &DockState, size: Size, interactive: bool) -> Geo {
        let mut g = Geo::default();
        let dock = Rectangle::new(Point::ORIGIN, size);
        let open = openness(&self.view.shown);
        place(
            self.layout_of(st),
            dock,
            &open,
            self.spacing,
            interactive,
            &mut g,
        );
        g
    }

    /// Rectangles as shown, with dividers once everything has settled.
    fn geo(&self, st: &DockState, size: Size) -> Geo {
        let mut g = self.target_geo(st, size, !st.moving && !st.drag.is_active());
        g.leaves = st.springs.cur;
        g
    }

    /// Feeds one input to the drag machine and carries out its effects.
    fn run(&self, st: &mut DockState, input: Input, size: Size, shell: &mut Shell<'_, M>) {
        if matches!(input, Input::Press(..)) {
            st.pv = state::PointerVel::default();
        }
        if matches!(input, Input::Cancel | Input::LayoutChanged) {
            st.ghost = None;
        }
        let before = std::mem::discriminant(&st.drag);
        let cx = Ctx {
            tree: &self.view.tree,
            shown: self.view.shown,
            size,
            spacing: self.spacing,
            params: &self.params,
        };
        let (drag, fx) = std::mem::take(&mut st.drag).step(input, &cx);
        st.drag = drag;
        let mut relayout = std::mem::discriminant(&st.drag) != before;
        for e in fx {
            match e {
                // Only outlined: the displayed layout stays the one the zones were computed on.
                Effect::Preview(t) => {
                    st.ghost = t
                        .zip(st.drag.pane())
                        .map(|(t, src)| apply(&self.view.tree, src, t, PREVIEW_ID));
                }
                Effect::Retarget => {
                    self.launch(st, size);
                    relayout = true;
                }
                Effect::Drop { src, target } => {
                    st.ghost = None;
                    st.preview = Some(apply(&self.view.tree, src, target, PREVIEW_ID));
                    self.launch(st, size);
                    relayout = true;
                    shell.publish((self.handlers.drop)(src, target));
                }
                Effect::Redraw => shell.request_redraw(),
                Effect::Capture => shell.capture_event(),
            }
        }
        shell.request_redraw();
        if relayout {
            shell.invalidate_layout();
        }
    }

    /// Sends the dragged pane toward its slot, keeping the pointer's momentum.
    fn launch(&self, st: &mut DockState, size: Size) {
        let Some(k) = st.drag.pane() else { return };
        let target = self.target_geo(st, size, false).leaves[k];
        st.springs.vel[k] = spring::momentum(st.springs.cur[k], st.pv.v, target);
    }
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for Dock<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<DockState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(DockState::new(self.view.version))
    }

    fn children(&self) -> Vec<WidgetTree> {
        self.children.iter().map(WidgetTree::new).collect()
    }

    fn diff(&self, tree: &mut WidgetTree) {
        tree.diff_children(&self.children);
        let st = tree.state.downcast_mut::<DockState>();
        if st.version != self.view.version {
            st.version = self.view.version;
            // The app has committed the dropped layout; it replaces the preview.
            st.preview = None;
        }
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        tree: &mut WidgetTree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let max = limits.max();
        // Panes are laid out once at the larger of their current and target sizes, then slid
        // and clipped while they spring, so motion costs no relayout.
        let specs: Panes<(Point, Size)> = {
            let st = tree.state.downcast_mut::<DockState>();
            let tgt = self.target_geo(st, max, false).leaves;
            if !st.initialised || st.size != max {
                // First layout or a window resize: jump, don't glide.
                st.springs = Springs {
                    cur: tgt,
                    vel: Panes::default(),
                };
                st.initialised = true;
                st.size = max;
                st.moving = false;
            }
            st.targets = tgt;
            let st = &*st;
            Panes::from_fn(|k| {
                // A lifted pane keeps its home slot reserved.
                if let (true, Some(f)) = (
                    st.drag.is_lifted() && st.drag.pane() == Some(k),
                    st.drag.frozen(),
                ) {
                    return (f.rects[k].position(), f.rects[k].size());
                }
                let (c, t) = (st.springs.cur[k], tgt[k]);
                (
                    t.position(),
                    Size::new(c.width.max(t.width), c.height.max(t.height)),
                )
            })
        };
        let min = Size::new(
            self.params.min_w.min(max.width),
            self.params.min_h.min(max.height),
        );
        let nodes = specs
            .into_values()
            .into_iter()
            .zip(self.children.iter_mut())
            .zip(tree.children.iter_mut())
            .map(|(((pos, sz), child), state)| {
                let size = Size::new(sz.width.max(min.width), sz.height.max(min.height));
                let l = layout::Limits::new(size, size);
                child
                    .as_widget_mut()
                    .layout(state, renderer, &l)
                    .move_to(pos)
            })
            .collect();
        layout::Node::with_children(max, nodes)
    }

    fn draw(
        &self,
        tree: &WidgetTree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.draw_all(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn operate(
        &mut self,
        tree: &mut WidgetTree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            for ((child, state), l) in self
                .children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                child.as_widget_mut().operate(state, l, renderer, operation);
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut WidgetTree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        self.handle(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &WidgetTree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.interaction(tree, layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut WidgetTree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        overlay::from_children(
            &mut self.children,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, M: 'a> From<Dock<'a, M>> for Element<'a, M> {
    fn from(w: Dock<'a, M>) -> Self {
        Element::new(w)
    }
}

/// Whether the drag is idle.
const fn idle(drag: &Drag) -> bool {
    matches!(drag, Drag::Idle)
}
