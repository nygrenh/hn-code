//! The iced shell: translates events into drag inputs, runs the resulting effects, and draws.
//! No layout or drop policy lives here.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget;
use iced::advanced::{Clipboard, Shell, overlay};
use iced::{Color, Element, Event, Length, Point, Rectangle, Size, Vector, mouse};

use super::drag::{Ctx, Drag, Effect, Input};
use super::fit::{Arrangement, FitOptions, fit};
use super::geom::{translate, visible};
use super::pane::{PANE_COUNT, Pane, Panes};
use super::params::Params;
use super::spring::{self, Springs};
use super::target::{PREVIEW_ID, Target, apply};
use super::tree::{Node, SplitId};

use crate::ui::host::{Custom, Inner, Kids, Refs, host};
use state::DockState;

mod draw;
mod events;
mod state;
mod tabs;

/// Height of the pane title bar that starts a drag.
const TITLE_H: f32 = 36.0;
// Defaults until the app passes its token metrics.
const SPACING: f32 = 8.0;
const TAB_H: f32 = 32.0;
const LABEL: f32 = 13.0;

/// What the dock shows.
#[derive(Clone, Debug)]
pub(crate) struct DockView {
    /// The committed layout.
    pub(crate) tree: Arc<Node>,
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
    active: Option<Pane>,
    title_height: f32,
    tab_height: f32,
    label_size: f32,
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

impl<'a, M: 'a> Dock<'a, M> {
    /// A dock showing `panes` arranged by `view`.
    pub(crate) fn new(
        view: DockView,
        panes: Panes<Element<'a, M>>,
        handlers: Handlers<'a, M>,
    ) -> Self {
        let initial = view.shown.set().next().unwrap_or(Pane::Conversation);
        Self {
            view,
            children: panes.into_values().into(),
            spacing: SPACING,
            active: None,
            title_height: 0.0,
            tab_height: 0.0,
            label_size: 0.0,
            params: Params::DEFAULT,
            handlers,
        }
        .with_active(initial)
        .with_metrics(SPACING, TITLE_H, TAB_H, LABEL)
        .with_tabs(Panes::from_fn(|pane| host(tabs::Label(pane), Vec::new())))
    }

    fn layout_of<'s>(&'s self, st: &'s DockState) -> &'s Node {
        st.preview.as_ref().unwrap_or(&self.view.tree)
    }

    /// Honors an app pane activation, such as a command palette action.
    pub(crate) fn with_active(mut self, active: Pane) -> Self {
        self.active = Some(active);
        self
    }

    /// Shell-derived logical pixel sizes. Outer padding is already in the iced limits.
    pub(crate) fn with_metrics(
        mut self,
        spacing: f32,
        title_height: f32,
        tab_height: f32,
        label_size: f32,
    ) -> Self {
        self.spacing = spacing;
        self.title_height = title_height;
        self.tab_height = tab_height;
        self.label_size = label_size;
        self
    }

    /// Replaces the labels on the tab entries without changing the pane child indices.
    pub(crate) fn with_tabs(mut self, labels: Panes<Element<'a, M>>) -> Self {
        self.children.truncate(PANE_COUNT);
        self.children.extend(labels.into_values());
        self
    }

    fn fit_options(&self, st: &DockState) -> FitOptions {
        let mut options = FitOptions::for_dock(self.view.shown, self.spacing, &self.params);
        options.tab_height = self.tab_height;
        let extra_chrome = (self.title_height - TITLE_H).max(0.0);
        options.mins = options
            .mins
            .map(|min| Size::new(min.width, min.height + extra_chrome));
        options.preferred = st.preferred;
        if let Some(active) = st.active.or(self.active) {
            options.preferred[active] = u64::MAX;
        }
        options
    }

    /// The only geometry used to lay out pane bodies and tab entries.
    fn target_geometry(&self, st: &DockState, size: Size) -> Arrangement {
        fit(
            self.layout_of(st),
            Rectangle::new(Point::ORIGIN, size),
            &self.fit_options(st),
        )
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
            options: self.fit_options(st),
            size,
            params: &self.params,
        };
        let (drag, fx) = std::mem::take(&mut st.drag).step(input, &cx);
        st.drag = drag;
        let mut relayout = std::mem::discriminant(&st.drag) != before;
        for e in fx {
            match e {
                // Only outlined: the displayed layout stays the one the zones were computed on.
                Effect::Preview(t) => {
                    st.ghost = t;
                }
                Effect::Retarget => {
                    self.launch(st, size);
                    relayout = true;
                }
                Effect::Drop { src, target } => {
                    st.ghost = None;
                    st.preview = Some(apply(&self.view.tree, src, target, PREVIEW_ID));
                    self.activate(st, src, shell);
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
        let target = self.target_geometry(st, size).panes[k];
        st.springs.vel[k] = spring::momentum(st.springs.cur[k], st.pv.v, target);
    }
}

impl<M> Custom<M> for Dock<'_, M> {
    type State = DockState;

    fn state(&self) -> DockState {
        DockState::new(self.view.version, self.active)
    }

    fn reconcile(&self, st: &mut DockState) -> Inner {
        if self.active != st.requested_active {
            st.requested_active = self.active;
            if let Some(pane) = self.active {
                st.activate(pane);
            }
        }
        if st.version != self.view.version {
            st.version = self.view.version;
            // The app has committed the dropped layout; it replaces the preview.
            st.preview = None;
        }
        Inner::Keep
    }

    // A hidden pane is not built, so its widget state waits untouched until it returns.
    fn parked(&self, index: usize) -> bool {
        Pane::ALL
            .get(index)
            .is_some_and(|pane| !self.view.shown[*pane])
    }

    fn size(&self, _: Refs<'_, '_, M>) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        st: &mut DockState,
        mut children: Kids<'_, '_, M>,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let max = limits.max();
        let layout = self.target_geometry(st, max);
        let targets = layout.panes;
        if st.arrangement != layout && matches!(st.drag, Drag::Pressed { .. }) {
            st.drag = Drag::Idle;
            st.tab_pressed = None;
        }
        if !st.initialised || st.size != max || st.arrangement.groups != layout.groups {
            st.springs = Springs {
                cur: targets,
                vel: Panes::default(),
            };
            st.initialised = true;
            st.size = max;
            st.moving = false;
        }
        for pane in Pane::ALL {
            if layout.tab(pane).is_none() {
                st.tab_focus[pane].0 = false;
            }
        }
        st.targets = targets;
        st.arrangement = layout;
        let labels = Panes::from_fn(|pane| {
            st.arrangement
                .tab(pane)
                .map_or(Rectangle::default(), |tab| tab.bounds)
        });
        let nodes = targets
            .into_values()
            .into_iter()
            .chain(labels.into_values())
            .zip(children.iter_mut())
            .map(|(bounds, mut child)| {
                if visible(bounds) {
                    let limits = layout::Limits::new(bounds.size(), bounds.size());
                    child.layout(renderer, &limits).move_to(bounds.position())
                } else {
                    layout::Node::new(Size::ZERO)
                }
            })
            .collect();
        layout::Node::with_children(max, nodes)
    }

    fn draw(
        &self,
        st: &DockState,
        children: Refs<'_, '_, M>,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.draw_all(
            st, children, renderer, theme, style, layout, cursor, viewport,
        );
    }

    fn operate(
        &mut self,
        st: &mut DockState,
        mut children: Kids<'_, '_, M>,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        let bounds = layout.bounds();
        let origin = Vector::new(bounds.x, bounds.y);
        #[cfg(test)]
        operation.custom(
            None,
            bounds,
            &mut DockMeasure::new(bounds, &st.arrangement, &self.view.shown),
        );
        operation.container(None, bounds);
        operation.traverse(&mut |operation| {
            for tab in st.arrangement.tabs().filter(|tab| visible(tab.bounds)) {
                let area = translate(tab.bounds, origin);
                operation.focusable(None, area, &mut st.tab_focus[tab.pane]);
                operation.text(None, area, tab.pane.title());
            }
            for ((pane, mut child), l) in Pane::ALL
                .into_iter()
                .zip(children.iter_mut())
                .zip(layout.children())
            {
                if visible(st.arrangement.panes[pane]) {
                    child.operate(l, renderer, operation);
                }
            }
        });
    }

    fn update(
        &mut self,
        st: &mut DockState,
        children: Kids<'_, '_, M>,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        self.handle(
            st, children, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
    }

    fn mouse_interaction(
        &self,
        st: &DockState,
        children: Refs<'_, '_, M>,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.interaction(st, children, layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        st: &'b mut DockState,
        children: Kids<'b, '_, M>,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        if st.drag.is_active() {
            return None;
        }
        let visible_children = Pane::ALL
            .into_iter()
            .map(|pane| visible(st.arrangement.panes[pane]))
            .chain(Pane::ALL.into_iter().map(|pane| {
                st.arrangement
                    .tab(pane)
                    .is_some_and(|tab| visible(tab.bounds))
            }));
        let overlays: Vec<_> = visible_children
            .zip(children)
            .zip(layout.children())
            .filter(|((visible, _), _)| *visible)
            .filter_map(|((_, child), child_layout)| {
                child.overlay(child_layout, renderer, viewport, translation)
            })
            .collect();
        (!overlays.is_empty()).then(|| overlay::Group::with_children(overlays).overlay())
    }
}

impl<'a, M: 'a> From<Dock<'a, M>> for Element<'a, M> {
    fn from(mut dock: Dock<'a, M>) -> Self {
        let children = std::mem::take(&mut dock.children);
        host(dock, children)
    }
}

/// Whether the drag is idle.
const fn idle(drag: &Drag) -> bool {
    matches!(drag, Drag::Idle)
}

#[cfg(test)]
#[derive(Debug)]
pub(crate) struct DockMeasure {
    pub(crate) bounds: Rectangle,
    pub(crate) panes: Panes<Rectangle>,
    pub(crate) tabs: Panes<Rectangle>,
    pub(crate) expected: usize,
}

#[cfg(test)]
impl DockMeasure {
    fn new(bounds: Rectangle, arrangement: &Arrangement, shown: &Panes<bool>) -> Self {
        let origin = Vector::new(bounds.x, bounds.y);
        Self {
            bounds,
            panes: arrangement.panes.map(|pane| translate(pane, origin)),
            tabs: Panes::from_fn(|pane| {
                arrangement
                    .tab(pane)
                    .map_or(Rectangle::default(), |tab| translate(tab.bounds, origin))
            }),
            expected: shown.count(),
        }
    }
}
