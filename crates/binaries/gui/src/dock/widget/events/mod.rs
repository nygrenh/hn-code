//! Events: per-frame animation, pointer and keyboard input.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::advanced::widget::Tree as WidgetTree;
use iced::advanced::{Clipboard, Layout, Shell};
use iced::{Event, Point, Rectangle, Size, Vector, keyboard, mouse, window};

use super::super::drag::{Drag, Input, Time};
use super::super::geom::{translate, visible};
use super::super::pane::{PANE_COUNT, Pane};
use super::super::spring;
use super::super::tree::Axis;
use super::state::DockState;
use super::tabs;
use super::{Dock, idle};

/// Stiffness of the lifted pane's glide after the pointer, rad/s.
const FOLLOW_OMEGA: f32 = 38.0;
/// Rate of the lifted pane's shrink, 1/s.
const LIFT_RATE: f32 = 16.0;
/// Shortest interval between redrawn lift scales.
const LIFT_STEP: Time = Time::from_millis(16);

/// How much of its size a lifted pane keeps, so the zones under it stay visible.
fn lifted_scale(home: Size) -> f32 {
    (400.0 / home.width)
        .min(420.0 / home.height)
        .clamp(0.25, 0.5)
}

impl<M> Dock<'_, M> {
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the iced Widget::update signature"
    )]
    pub(super) fn handle(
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
        let bounds = layout.bounds();
        let origin = Vector::new(bounds.x, bounds.y);
        let size = bounds.size();

        // The tree, the shown panes or the size changed mid-drag: the frozen zones are stale.
        {
            let st = tree.state.downcast_mut::<DockState>();
            let options = self.fit_options(st);
            if st
                .drag
                .frozen()
                .is_some_and(|f| !f.matches(&self.view.tree, &options, size))
            {
                st.tab_pressed = None;
                self.run(st, Input::LayoutChanged, size, shell);
            }
        }
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            self.frame(tree.state.downcast_mut(), *now, size, shell);
        }

        let st = tree.state.downcast_mut::<DockState>();
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Enter | keyboard::key::Named::Space),
            ..
        }) = event
            && let Some(pane) = Pane::ALL.into_iter().find(|pane| st.tab_focus[*pane].0)
        {
            self.activate(st, pane, shell);
            shell.capture_event();
            return;
        }
        let (moving, dragging) = (st.moving, st.drag.is_active());
        let geo = &st.arrangement;
        if !dragging && !(moving && matches!(event, Event::Mouse(_))) {
            for (((k, child), state), child_layout) in Pane::ALL
                .into_iter()
                .zip(self.children.iter_mut())
                .zip(tree.children.iter_mut())
                .zip(layout.children())
            {
                let r = translate(geo.panes[k], origin);
                if !visible(r) {
                    continue;
                }
                let cur = if cursor.is_over(r) {
                    cursor
                } else {
                    mouse::Cursor::Unavailable
                };
                child.as_widget_mut().update(
                    state,
                    event,
                    child_layout,
                    cur,
                    renderer,
                    clipboard,
                    shell,
                    viewport,
                );
            }
        }

        if !dragging {
            for (((pane, label), state), label_layout) in Pane::ALL
                .into_iter()
                .zip(self.children.iter_mut().skip(PANE_COUNT))
                .zip(tree.children.iter_mut().skip(PANE_COUNT))
                .zip(layout.children().skip(PANE_COUNT))
            {
                if let Some(tab) = geo.tab(pane).filter(|tab| visible(tab.bounds)) {
                    let at = translate(tab.bounds, origin);
                    let cursor = if cursor.is_over(at) {
                        cursor
                    } else {
                        mouse::Cursor::Unavailable
                    };
                    label.as_widget_mut().update(
                        state,
                        event,
                        label_layout,
                        cursor,
                        renderer,
                        clipboard,
                        shell,
                        viewport,
                    );
                }
            }
        }
        let over_handle = cursor.position().filter(|_| !dragging).and_then(|pos| {
            geo.handles
                .iter()
                .find(|h| translate(h.hit, origin).contains(pos))
                .copied()
        });
        let hovered = over_handle.map(|h| h.id);
        if hovered != st.hovered {
            st.hovered = hovered;
            shell.request_redraw();
        }
        let local = |p: Point| Point::new(p.x - origin.x, p.y - origin.y);
        let lifted = st.drag.is_lifted();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some((pane, point)) = cursor.position().and_then(|point| {
                    let local = local(point);
                    geo.tabs()
                        .find(|tab| visible(tab.bounds) && tab.bounds.contains(local))
                        .map(|tab| (tab.pane, local))
                }) && !lifted
                {
                    if matches!(st.drag, Drag::Settling { .. }) {
                        st.drag = Drag::Idle;
                    }
                    st.tab_pressed = Some(pane);
                    tabs::focus(st, pane);
                    self.run(st, Input::Press(pane, point), size, shell);
                    shell.capture_event();
                    return;
                }
                st.tab_focus = Default::default();
                // Remember which pane was used last, for keyboard moves.
                let panes = geo.panes;
                let leaf = |k: Pane| translate(panes[k], origin);
                let under = cursor.position().and_then(|pos| {
                    Pane::ALL
                        .into_iter()
                        .find(|&k| leaf(k).contains(pos) && visible(leaf(k)))
                });
                if let Some(k) = under.filter(|&k| st.active != Some(k)) {
                    self.activate(st, k, shell);
                }
                if shell.is_event_captured() || lifted {
                    return;
                }
                // A press during a settle ends the glide so the next drag starts at once.
                if matches!(st.drag, Drag::Settling { .. }) {
                    st.drag = Drag::Idle;
                    shell.invalidate_layout();
                }
                if let Some(h) = over_handle {
                    st.resizing = Some(h.id);
                    shell.capture_event();
                } else if let Some(pos) = cursor.position() {
                    let title = Pane::ALL.into_iter().find(|&k| {
                        let r = leaf(k);
                        let bar = Size::new(r.width, self.title_height.min(r.height));
                        visible(r) && Rectangle::new(r.position(), bar).contains(pos)
                    });
                    if let Some(k) = title {
                        self.run(st, Input::Press(k, local(pos)), size, shell);
                        // Keep frames coming so the drag clock is fresh when it starts.
                        shell.request_redraw();
                    }
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if let Some(id) = st.resizing {
                    if let Some(h) = geo.handles.iter().find(|h| h.id == id)
                        && let Some(ratio) = h.ratio_at(local(*position), self.spacing)
                    {
                        shell.publish((self.handlers.resize)(id, ratio));
                    }
                    shell.capture_event();
                } else if matches!(st.drag, Drag::Pressed { .. }) || lifted {
                    let now = st.now;
                    self.run(st, Input::Move(local(*position), now), size, shell);
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                st.resizing = None;
                let tab = st.tab_pressed.take();
                let select = tab.filter(|pane| {
                    matches!(st.drag, Drag::Pressed { .. })
                        && st.arrangement.tab(*pane).is_some_and(|tab| {
                            cursor
                                .position()
                                .is_some_and(|at| tab.bounds.contains(local(at)))
                        })
                });
                self.run(st, Input::Release, size, shell);
                if let Some(pane) = select {
                    self.activate(st, pane, shell);
                    shell.capture_event();
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            }) if lifted => self.run(st, Input::Cancel, size, shell),
            Event::Window(window::Event::Unfocused) => {
                st.tab_pressed = None;
                self.run(st, Input::Cancel, size, shell);
            }
            _ => {}
        }
    }

    /// Advances the drag and the springs once per frame.
    fn frame(
        &self,
        st: &mut DockState,
        now: std::time::Instant,
        size: Size,
        shell: &mut Shell<'_, M>,
    ) {
        let epoch = *st.epoch.get_or_insert(now);
        st.now = now.saturating_duration_since(epoch);
        let now_t = st.now;
        // A live drag keeps testing its target so the delay can elapse without pointer motion.
        if let Some(at) = st.drag.at() {
            st.pv.sample(at, now_t);
            self.run(st, Input::Tick(now_t), size, shell);
        }
        let dt = spring::dt(st.last_tick, now_t);
        st.last_tick = Some(now_t);
        let targets = self.target_geometry(st, size).panes;
        // The lifted pane glides after the pointer instead of snapping to it.
        let held = (
            st.drag.pane(),
            st.drag.at(),
            st.drag.grab(),
            st.drag.frozen().map(|f| f.home),
        );
        let pinned = if let (Some(k), Some(at), Some(grab), Some(home)) = held {
            let start = ([st.springs.cur[k].x, st.springs.cur[k].y], [0.0; 2]);
            let ([x, y], [vx, vy]) = st.follow.get_or_insert(start);
            spring::spring_with(x, vx, at.x - grab.x, dt, FOLLOW_OMEGA);
            spring::spring_with(y, vy, at.y - grab.y, dt, FOLLOW_OMEGA);
            let pos = Point::new(*x, *y);
            st.grab = grab;
            st.lift_scale = lifted_scale(home.size());
            Some((k, Rectangle::new(pos, home.size())))
        } else {
            st.follow = None;
            None
        };
        let want_lift = if st.drag.is_lifted() { 1.0 } else { 0.0 };
        st.lift += (want_lift - st.lift) * (1.0 - (-LIFT_RATE * dt).exp());
        let lifting = (want_lift - st.lift).abs() > 0.005;
        if !lifting {
            st.lift = want_lift;
        }
        // Glyphs are re-rasterised at every new scale, so the shrink steps at ~60 Hz.
        if !lifting || now_t.saturating_sub(st.lift_at) >= LIFT_STEP {
            st.lift_shown = st.lift;
            st.lift_at = now_t;
        }
        let was_moving = st.moving;
        let moving = spring::tick(&mut st.springs, &targets, pinned, dt);
        st.moving = moving;
        // Retargeted (a drop, a toggle, a snap): lay out once for the new sizes.
        let mut relayout = spring::needs_layout(&targets, &st.targets) || (was_moving && !moving);
        // A released pane is done once it has settled.
        if let (Drag::Settling { dropped, .. }, false) = (&st.drag, moving) {
            if !dropped {
                st.preview = None;
            }
            st.drag = Drag::Idle;
            relayout = true;
        }
        if relayout {
            shell.invalidate_layout();
        }
        if moving || lifting || !idle(&st.drag) {
            shell.request_redraw();
        }
    }

    pub(super) fn interaction(
        &self,
        tree: &WidgetTree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let st = tree.state.downcast_ref::<DockState>();
        if st.drag.is_active() {
            return mouse::Interaction::Grabbing;
        }
        let bounds = layout.bounds();
        let origin = Vector::new(bounds.x, bounds.y);
        let geo = &st.arrangement;
        if geo
            .tabs()
            .any(|tab| visible(tab.bounds) && cursor.is_over(translate(tab.bounds, origin)))
        {
            return mouse::Interaction::Pointer;
        }
        let over = |h: &&super::super::fit::FitHandle| {
            st.resizing == Some(h.id) || cursor.is_over(translate(h.hit, origin))
        };
        if let Some(h) = geo.handles.iter().find(over) {
            return match h.axis {
                Axis::Row => mouse::Interaction::ResizingHorizontally,
                Axis::Col => mouse::Interaction::ResizingVertically,
            };
        }
        for (((k, child), state), child_layout) in Pane::ALL
            .into_iter()
            .zip(&self.children)
            .zip(&tree.children)
            .zip(layout.children())
        {
            if cursor.is_over(translate(geo.panes[k], origin)) {
                return child.as_widget().mouse_interaction(
                    state,
                    child_layout,
                    cursor,
                    viewport,
                    renderer,
                );
            }
        }
        mouse::Interaction::None
    }
}
