//! Headless coverage of the actual dock widget and inactive-child routing.
use crate::prelude::*;

use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;

use iced::advanced::widget::{Id, Operation};
use iced::advanced::{Clipboard, Layout, Shell, layout, overlay};
use iced::{Color, Event, Font, Length, Pixels, Point, Rectangle, Size, Theme, Vector, mouse};
use iced_runtime::user_interface::{Cache, UserInterface};

use crate::dock::geom::visible;
use crate::dock::{Dock, DockMeasure, DockView, Handlers, Pane, Panes, SplitId, Target};
use crate::ui::host::{Custom, Kids, Refs, host};

use super::{all, three_columns};

#[derive(Debug, PartialEq)]
enum Message {
    Activate(Pane),
    Drop(Pane, Target),
    Resize(SplitId, f32),
}

#[derive(Default)]
struct Calls {
    layout: Cell<usize>,
    update: Cell<usize>,
    operate: Cell<usize>,
    overlay: Cell<usize>,
    cursor_seen: Cell<bool>,
}

struct Probe(Rc<Calls>);

impl Custom<Message> for Probe {
    type State = ();

    fn state(&self) {}

    fn size(&self, _: Refs<'_, '_, Message>) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        (): &mut (),
        _: Kids<'_, '_, Message>,
        _: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.0.layout.set(self.0.layout.get() + 1);
        layout::Node::new(limits.max())
    }

    fn operate(
        &mut self,
        (): &mut (),
        _: Kids<'_, '_, Message>,
        _: Layout<'_>,
        _: &iced::Renderer,
        _: &mut dyn Operation,
    ) {
        self.0.operate.set(self.0.operate.get() + 1);
    }

    fn update(
        &mut self,
        (): &mut (),
        _: Kids<'_, '_, Message>,
        _: &Event,
        _: Layout<'_>,
        cursor: mouse::Cursor,
        _: &iced::Renderer,
        _: &mut dyn Clipboard,
        _: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        self.0.cursor_seen.set(cursor.position().is_some());
        self.0.update.set(self.0.update.get() + 1);
    }

    fn overlay<'b>(
        &'b mut self,
        (): &'b mut (),
        _: Kids<'b, '_, Message>,
        _: Layout<'b>,
        _: &iced::Renderer,
        _: &Rectangle,
        _: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        self.0.overlay.set(self.0.overlay.get() + 1);
        None
    }
}

#[derive(Default)]
struct Measure {
    bounds: Option<Rectangle>,
    panes: Panes<Rectangle>,
    tabs: Panes<Rectangle>,
    expected: usize,
}

impl Operation for Measure {
    fn traverse(&mut self, descend: &mut dyn FnMut(&mut dyn Operation)) {
        descend(self);
    }

    fn custom(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Any) {
        if let Some(measure) = state.downcast_ref::<DockMeasure>() {
            self.bounds = Some(measure.bounds);
            self.panes = measure.panes;
            self.tabs = measure.tabs;
            self.expected = measure.expected;
        }
    }
}

#[test]
fn tab_selection_changes_the_real_widget_and_filters_inactive_children() {
    let calls = Panes::from_fn(|_| Rc::new(Calls::default()));
    let root = Dock::new(
        DockView {
            tree: three_columns().into(),
            version: 0,
            shown: all(),
            accent: Color::WHITE,
        },
        Panes::from_fn(|pane| host(Probe(Rc::clone(&calls[pane])), Vec::new())),
        Handlers {
            resize: Box::new(Message::Resize),
            drop: Box::new(Message::Drop),
            activate: Box::new(Message::Activate),
        },
    )
    .with_active(Pane::Conversation);
    let size = Size::new(360.0, 520.0);
    let mut renderer =
        iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(Font::DEFAULT, Pixels(14.0)));
    let mut ui = UserInterface::build(root, size, Cache::default(), &mut renderer);
    let mut measure = Measure::default();
    ui.operate(&renderer, &mut measure);
    assert_eq!(measure.expected, 3);
    assert_eq!(measure.bounds, Some(Rectangle::with_size(size)));
    assert!(visible(measure.panes[Pane::Conversation]));
    assert!(!visible(measure.panes[Pane::Queue]));
    assert!(visible(measure.tabs[Pane::Queue]));

    let queue = measure.tabs[Pane::Queue];
    let cursor = mouse::Cursor::Available(Point::new(queue.center_x(), queue.center_y()));
    let mut messages = Vec::new();
    let mut clipboard = iced::advanced::clipboard::Null;
    let mut send = |events: &[Event],
                    ui: &mut UserInterface<'_, Message, Theme, iced::Renderer>| {
        let _updated = ui.update(events, cursor, &mut renderer, &mut clipboard, &mut messages);
    };
    send(
        &[Event::Mouse(mouse::Event::CursorMoved {
            position: cursor.position().expect("point"),
        })],
        &mut ui,
    );
    assert_eq!(calls[Pane::Queue].layout.get(), 0);
    assert_eq!(calls[Pane::Queue].update.get(), 0);
    assert_eq!(calls[Pane::Queue].operate.get(), 0);
    assert_eq!(calls[Pane::Queue].overlay.get(), 0);
    assert!(calls[Pane::Conversation].update.get() > 0);
    send(
        &[
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ],
        &mut ui,
    );
    assert_eq!(messages, [Message::Activate(Pane::Queue)]);
    ui.operate(&renderer, &mut measure);
    assert!(!visible(measure.panes[Pane::Conversation]));
    assert!(visible(measure.panes[Pane::Queue]));
    assert_eq!(measure.tabs[Pane::Queue], queue);
}

struct FocusAt(Rectangle);

impl Operation for FocusAt {
    fn traverse(&mut self, descend: &mut dyn FnMut(&mut dyn Operation)) {
        descend(self);
    }

    fn focusable(
        &mut self,
        _: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn iced::advanced::widget::operation::Focusable,
    ) {
        if bounds == self.0 {
            state.focus();
        }
    }
}

#[test]
fn scaled_tab_chrome_and_keyboard_selection_use_the_widget_geometry() {
    use iced::keyboard::{self, Key, key};

    let root = Dock::new(
        DockView {
            tree: three_columns().into(),
            version: 0,
            shown: all(),
            accent: Color::WHITE,
        },
        Panes::from_fn(|_| host(Probe(Rc::new(Calls::default())), Vec::new())),
        Handlers {
            resize: Box::new(Message::Resize),
            drop: Box::new(Message::Drop),
            activate: Box::new(Message::Activate),
        },
    )
    .with_active(Pane::Conversation)
    .with_metrics(8.0, 54.0, 48.0, 18.0);
    let mut renderer =
        iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(Font::DEFAULT, Pixels(14.0)));
    let mut ui = UserInterface::build(
        root,
        Size::new(360.0, 520.0),
        Cache::default(),
        &mut renderer,
    );
    let mut measure = Measure::default();
    ui.operate(&renderer, &mut measure);
    assert_eq!(measure.tabs[Pane::Queue].height, 48.0);
    assert_eq!(measure.panes[Pane::Conversation].y, 48.0);
    ui.operate(&renderer, &mut FocusAt(measure.tabs[Pane::Queue]));

    let key = Key::Named(key::Named::Enter);
    let enter = Event::Keyboard(keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: key::Physical::Code(key::Code::Enter),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    });
    let mut clipboard = iced::advanced::clipboard::Null;
    let mut messages = Vec::new();
    let (_, statuses) = ui.update(
        &[enter],
        mouse::Cursor::Unavailable,
        &mut renderer,
        &mut clipboard,
        &mut messages,
    );
    assert_eq!(messages, [Message::Activate(Pane::Queue)]);
    assert_eq!(statuses, [iced::event::Status::Captured]);
}

#[test]
fn a_pane_keeps_the_pointer_while_a_press_inside_it_is_held() {
    let calls = Panes::from_fn(|_| Rc::new(Calls::default()));
    let root = Dock::new(
        DockView {
            tree: three_columns().into(),
            version: 0,
            shown: all(),
            accent: Color::WHITE,
        },
        Panes::from_fn(|pane| host(Probe(Rc::clone(&calls[pane])), Vec::new())),
        Handlers {
            resize: Box::new(Message::Resize),
            drop: Box::new(Message::Drop),
            activate: Box::new(Message::Activate),
        },
    )
    .with_active(Pane::Conversation);
    let mut renderer =
        iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(Font::DEFAULT, Pixels(14.0)));
    let mut ui = UserInterface::build(
        root,
        Size::new(360.0, 520.0),
        Cache::default(),
        &mut renderer,
    );
    let mut measure = Measure::default();
    ui.operate(&renderer, &mut measure);
    let pane = measure.panes[Pane::Conversation];
    let inside = Point::new(pane.center_x(), pane.center_y());
    let outside = Point::new(pane.x + pane.width + 5.0, pane.center_y());
    let mut send = |event: mouse::Event, at: Point, ui: &mut UserInterface<'_, _, _, _>| {
        let _updated = ui.update(
            &[Event::Mouse(event)],
            mouse::Cursor::Available(at),
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut Vec::new(),
        );
    };
    let seen = || calls[Pane::Conversation].cursor_seen.get();
    send(
        mouse::Event::ButtonPressed(mouse::Button::Left),
        inside,
        &mut ui,
    );
    send(
        mouse::Event::CursorMoved { position: outside },
        outside,
        &mut ui,
    );
    assert!(
        seen(),
        "a held pane must keep the pointer outside its bounds"
    );
    send(
        mouse::Event::ButtonReleased(mouse::Button::Left),
        outside,
        &mut ui,
    );
    send(
        mouse::Event::CursorMoved { position: outside },
        outside,
        &mut ui,
    );
    assert!(!seen(), "after release the pointer outside is hidden again");
}
