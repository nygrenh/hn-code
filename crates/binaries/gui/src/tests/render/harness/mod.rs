//! Operations and input events against the actual software-rendered widget tree.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::any::Any;
use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

use iced::advanced::clipboard;
use iced::advanced::renderer;
use iced::advanced::widget::{
    Id, Operation,
    operation::{Focusable, Outcome, Scrollable},
};
use iced::futures::{FutureExt, StreamExt};
use iced::{Color, Element, Event, Font, Pixels, Rectangle, Size, Vector, mouse, window};
use iced_runtime::Action;
use iced_runtime::user_interface::{Cache, State, UserInterface};
use iced_tiny_skia::graphics::Viewport;

use crate::app::Message;
use crate::settings::{CODE_FONT, Settings, UI_FONT};
use crate::theme::Pal;
use crate::ui::{BarMeasure, Ctx, Look, SizeClass};

pub(in crate::tests) fn context(size: Size, dark: bool, scale: f32) -> Ctx {
    let settings = Settings {
        ui_font: UI_FONT * scale,
        code_font: CODE_FONT * scale,
        reduce_motion: true,
        ..Settings::default()
    };
    Ctx {
        look: Look::new(Pal::new(dark), &settings).sized(size),
        size: SizeClass::of(size),
        now: Instant::now(),
    }
}

pub(in crate::tests) struct Harness<'a> {
    pub(super) ui: UserInterface<'a, Message, iced::Theme, iced::Renderer>,
    pub(super) renderer: iced::Renderer,
    physical: Size<u32>,
}

pub(super) fn software_renderer() -> iced::Renderer {
    crate::fonts::install();
    let font = Font::DEFAULT;
    iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(font, Pixels(14.0)))
}

impl<'a> Harness<'a> {
    pub(in crate::tests) fn new(
        root: impl Into<Element<'a, Message>>,
        width: u16,
        height: u16,
    ) -> Self {
        Self::with_renderer(root, width, height, software_renderer())
    }

    pub(super) fn with_renderer(
        root: impl Into<Element<'a, Message>>,
        width: u16,
        height: u16,
        mut renderer: iced::Renderer,
    ) -> Self {
        let size = Size::new(f32::from(width), f32::from(height));
        let ui = UserInterface::build(root, size, Cache::default(), &mut renderer);
        Self {
            ui,
            renderer,
            physical: Size::new(u32::from(width), u32::from(height)),
        }
    }

    pub(super) fn into_renderer(self) -> iced::Renderer {
        self.renderer
    }

    /// Releases the borrow of the state behind the tree, keeping widget state.
    pub(in crate::tests) fn suspend(self) -> (Cache, iced::Renderer) {
        (self.ui.into_cache(), self.renderer)
    }

    pub(in crate::tests) fn resume(
        root: impl Into<Element<'a, Message>>,
        (cache, mut renderer): (Cache, iced::Renderer),
        width: u16,
        height: u16,
    ) -> Self {
        let size = Size::new(f32::from(width), f32::from(height));
        let ui = UserInterface::build(root, size, cache, &mut renderer);
        Self {
            ui,
            renderer,
            physical: Size::new(u32::from(width), u32::from(height)),
        }
    }

    pub(super) fn rebuild(self, root: impl Into<Element<'a, Message>>) -> Self {
        let Self {
            ui,
            mut renderer,
            physical,
        } = self;
        let size = Viewport::with_physical_size(physical, 1.0).logical_size();
        let ui = UserInterface::build(root, size, ui.into_cache(), &mut renderer);
        Self {
            ui,
            renderer,
            physical,
        }
    }

    pub(in crate::tests) fn send(
        &mut self,
        events: &[Event],
        cursor: mouse::Cursor,
    ) -> Vec<Message> {
        let mut messages = Vec::new();
        let _updated = self.ui.update(
            events,
            cursor,
            &mut self.renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        messages
    }

    /// Delivers one event; returns the messages widgets sent and whether one used it.
    pub(in crate::tests) fn dispatch(
        &mut self,
        event: Event,
        cursor: mouse::Cursor,
    ) -> (Vec<Message>, iced::event::Status) {
        let mut messages = Vec::new();
        let (_state, statuses) = self.ui.update(
            &[event],
            cursor,
            &mut self.renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        (messages, statuses[0])
    }

    pub(in crate::tests) fn focus(&mut self, id: impl Into<Id>) {
        let mut focus = iced::advanced::widget::operation::focusable::focus::<()>(id.into());
        self.ui.operate(
            &self.renderer,
            &mut iced::advanced::widget::operation::black_box(&mut focus),
        );
    }

    /// Runs the widget operations of a task, as the runtime would.
    pub(in crate::tests) fn apply(&mut self, task: iced::Task<Message>) {
        let Some(mut stream) = iced_runtime::task::into_stream(task) else {
            return;
        };
        // Widget actions are ready at once; anything still pending needs a runtime.
        while let Some(Some(action)) = stream.next().now_or_never() {
            if let Action::Widget(mut operation) = action {
                self.operate(operation.as_mut());
            }
        }
    }

    /// Runs `operation` and whatever it chains, as the runtime would.
    pub(in crate::tests) fn operate(&mut self, operation: &mut dyn Operation) {
        self.ui.operate(&self.renderer, operation);
        let mut outcome = operation.finish();
        while let Outcome::Chain(mut next) = outcome {
            self.ui.operate(&self.renderer, next.as_mut());
            outcome = next.finish();
        }
    }

    /// The next redraw the widgets ask for after one at `now`.
    pub(in crate::tests) fn redraw_after(&mut self, now: Instant) -> window::RedrawRequest {
        let redraw = Event::Window(window::Event::RedrawRequested(now));
        let (state, _) = self.ui.update(
            &[redraw],
            mouse::Cursor::Unavailable,
            &mut self.renderer,
            &mut clipboard::Null,
            &mut Vec::new(),
        );
        match state {
            State::Updated { redraw_request, .. } => redraw_request,
            State::Outdated => window::RedrawRequest::NextFrame,
        }
    }

    pub(in crate::tests) fn measure(&mut self) -> Measure {
        let mut measure = Measure::default();
        self.ui.operate(&self.renderer, &mut measure);
        measure
    }

    pub(in crate::tests) fn record_frame(&mut self, pal: Pal, cursor: mouse::Cursor) {
        let style = renderer::Style {
            text_color: pal.text,
        };
        let theme = if pal.dark {
            iced::Theme::Dark
        } else {
            iced::Theme::Light
        };
        self.ui.draw(&mut self.renderer, &theme, &style, cursor);
    }

    pub(in crate::tests) fn draw(&mut self, pal: Pal, cursor: mouse::Cursor) -> tiny_skia::Pixmap {
        let viewport = Viewport::with_physical_size(self.physical, 1.0);
        self.draw_damaged(pal, cursor, Rectangle::with_size(viewport.logical_size()))
    }

    /// Records a frame and presents only `damage`, as a caret blink does.
    pub(in crate::tests) fn draw_damaged(
        &mut self,
        pal: Pal,
        cursor: mouse::Cursor,
        damage: Rectangle,
    ) -> tiny_skia::Pixmap {
        self.record_frame(pal, cursor);
        let iced::Renderer::Secondary(sk) = &mut self.renderer else {
            panic!("software renderer requested");
        };
        let mut pixmap = tiny_skia::Pixmap::new(self.physical.width, self.physical.height)
            .expect("non-empty render");
        let mut mask = tiny_skia::Mask::new(self.physical.width, self.physical.height)
            .expect("non-empty render");
        let viewport = Viewport::with_physical_size(self.physical, 1.0);
        sk.draw(
            &mut pixmap.as_mut(),
            &mut mask,
            &viewport,
            &[damage],
            pal.bg,
        );
        pixmap
    }
}

pub(super) fn write_png(pixmap: &tiny_skia::Pixmap, directory: &Path, name: &str) {
    std::fs::create_dir_all(directory).expect("render evidence directory");
    // The renderer draws BGRA; swap so the file shows the real colours.
    let mut rgba = pixmap.clone();
    for pixel in rgba.data_mut().as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    rgba.save_png(directory.join(format!("{name}.png")))
        .expect("save render evidence");
}

struct TextRegion {
    bounds: Rectangle,
    label: String,
    scroll: Option<Id>,
    visible: bool,
}

struct TextScroll {
    id: Option<Id>,
    clip: Option<Rectangle>,
    translation: Vector,
}

#[derive(Default)]
pub(in crate::tests) struct Measure {
    pub(super) bars: Vec<(Rectangle, BarMeasure)>,
    pub(super) docks: Vec<crate::dock::DockMeasure>,
    pub(super) containers: HashMap<Id, Rectangle>,
    pub(in crate::tests) scrolling: HashMap<Id, (Rectangle, Vector)>,
    pub(in crate::tests) focused: Vec<Id>,
    /// Built turns, unscrolled.
    pub(in crate::tests) turns: Vec<(client_state::re_exports::TurnId, Rectangle)>,
    text: Vec<TextRegion>,
    pending_scroll: Option<TextScroll>,
    active_scroll: Option<TextScroll>,
}

impl Measure {
    pub(in crate::tests) fn text(&self) -> impl Iterator<Item = &str> {
        self.text.iter().map(|region| region.label.as_str())
    }

    pub(super) fn text_regions<'a>(
        &'a self,
        bounds: Rectangle,
        scroll: Option<&'a Id>,
    ) -> impl Iterator<Item = (Rectangle, &'a str)> {
        self.text.iter().filter_map(move |region| {
            (region.visible
                && scroll.is_none_or(|id| region.scroll.as_ref() == Some(id))
                && positive(region.bounds)
                && within(region.bounds, bounds))
            .then_some((region.bounds, region.label.as_str()))
        })
    }
}

impl Operation for Measure {
    fn traverse(&mut self, children: &mut dyn FnMut(&mut dyn Operation)) {
        if let Some(scroll) = self.pending_scroll.take() {
            let parent = self.active_scroll.replace(scroll);
            children(self);
            self.active_scroll = parent;
        } else {
            children(self);
        }
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if let Some(id) = id {
            self.containers.insert(id.clone(), bounds);
        }
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        if let Some(id) = id {
            self.scrolling.insert(id.clone(), (bounds, translation));
        }
        let parent_translation = self
            .active_scroll
            .as_ref()
            .map_or(Vector::ZERO, |parent| parent.translation);
        let clip = bounds - parent_translation;
        let clip = self.active_scroll.as_ref().map_or(Some(clip), |parent| {
            parent.clip.and_then(|bounds| bounds.intersection(&clip))
        });
        self.pending_scroll = Some(TextScroll {
            id: id.cloned(),
            clip,
            translation: parent_translation + translation,
        });
    }

    fn focusable(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        if state.is_focused()
            && let Some(id) = id
        {
            self.focused.push(id.clone());
        }
    }

    fn text(&mut self, _: Option<&Id>, bounds: Rectangle, text: &str) {
        let (bounds, scroll, visible) =
            self.active_scroll
                .as_ref()
                .map_or((bounds, None, true), |scroll| {
                    let bounds = bounds - scroll.translation;
                    (
                        bounds,
                        scroll.id.clone(),
                        scroll.clip.is_some_and(|clip| within(bounds, clip)),
                    )
                });
        self.text.push(TextRegion {
            bounds,
            label: text.to_owned(),
            scroll,
            visible,
        });
    }

    fn custom(&mut self, _: Option<&Id>, bounds: Rectangle, data: &mut dyn Any) {
        if let Some(mark) = data.downcast_ref::<crate::conversation::window::TurnMark>() {
            self.turns.push((mark.0, bounds));
        }
        if let Some(bar) = data.downcast_ref::<BarMeasure>() {
            self.bars.push((bounds, bar.clone()));
        }
        if let Some(dock) = data.downcast_ref::<crate::dock::DockMeasure>() {
            self.docks.push(crate::dock::DockMeasure {
                bounds: dock.bounds,
                panes: dock.panes,
                tabs: dock.tabs,
                expected: dock.expected,
            });
        }
    }
}

pub(super) fn within(inner: Rectangle, outer: Rectangle) -> bool {
    const ROUNDING: f32 = 0.1;
    inner.x >= outer.x - ROUNDING
        && inner.y >= outer.y - ROUNDING
        && inner.x + inner.width <= outer.x + outer.width + ROUNDING
        && inner.y + inner.height <= outer.y + outer.height + ROUNDING
}

pub(super) fn positive(bounds: Rectangle) -> bool {
    bounds.width > 0.1 && bounds.height > 0.1
}

pub(super) fn overlaps(a: Rectangle, b: Rectangle) -> bool {
    a.intersection(&b).is_some_and(positive)
}
