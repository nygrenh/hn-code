//! Window sizing and the compact sidebar.
use crate::prelude::*;

use std::time::Instant;

use iced::{Size, Task, window};

use crate::ui::{Ctx, SizeClass};

use super::{App, Message};

pub(super) const DEFAULT_SIZE: Size = Size::new(1280.0, 820.0);
pub(super) const MIN_SIZE: Size = Size::new(480.0, 400.0);

fn clamp(wanted: Size, monitor: Size) -> Size {
    Size::new(
        wanted.width.min(monitor.width),
        wanted.height.min(monitor.height),
    )
}

impl App {
    pub(crate) fn view_ctx(&self) -> Ctx {
        Ctx {
            look: self
                .look()
                .sized(self.viewport)
                .focused(self.feedback.focused()),
            size: SizeClass::of(self.viewport),
            now: Instant::now(),
        }
    }

    pub(super) fn opened_window(&mut self, id: window::Id) -> Task<Message> {
        if self.window.replace(id).is_some() {
            return Task::none();
        }
        window::monitor_size(id).map(move |monitor| Message::MonitorSize(id, monitor))
    }

    pub(super) fn initial_monitor(
        &mut self,
        id: window::Id,
        monitor: Option<Size>,
    ) -> Task<Message> {
        if self.window != Some(id) {
            return Task::none();
        }
        let show = window::set_mode(id, window::Mode::Windowed);
        if let Some(size) = monitor.filter(|size| size.width > 0.0 && size.height > 0.0) {
            self.viewport = clamp(DEFAULT_SIZE, size);
            window::set_min_size(id, Some(clamp(MIN_SIZE, size)))
                .chain(window::resize(id, self.viewport))
                .chain(show)
        } else {
            show
        }
    }

    pub(super) fn resized_window(&mut self, id: window::Id, size: Size) {
        if self.window.is_none_or(|current| current == id) {
            self.viewport = size;
            if SizeClass::of(size) != SizeClass::Compact {
                self.layers.set_sidebar(false);
            }
        }
    }

    pub(super) fn toggle_sidebar(&mut self) {
        if SizeClass::of(self.viewport) == SizeClass::Compact {
            self.layers.set_sidebar(!self.layers.sidebar());
        } else {
            self.sidebar = !self.sidebar;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    use super::{DEFAULT_SIZE, MIN_SIZE, Size, SizeClass, clamp};

    #[test]
    fn startup_clamps_each_dimension_to_the_monitor() {
        assert_eq!(
            clamp(DEFAULT_SIZE, Size::new(640.0, 1000.0)),
            Size::new(640.0, 820.0)
        );
        assert_eq!(
            clamp(DEFAULT_SIZE, Size::new(2000.0, 700.0)),
            Size::new(1280.0, 700.0)
        );
        assert_eq!(
            clamp(MIN_SIZE, Size::new(400.0, 300.0)),
            Size::new(400.0, 300.0)
        );
    }

    #[test]
    fn size_classes_follow_logical_width() {
        assert_eq!(SizeClass::of(Size::new(640.0, 900.0)), SizeClass::Compact);
        assert_eq!(SizeClass::of(Size::new(760.0, 600.0)), SizeClass::Medium);
        assert_eq!(SizeClass::of(Size::new(1120.0, 820.0)), SizeClass::Wide);
    }
    #[test]
    fn compact_sidebar_does_not_change_the_saved_wide_preference() {
        let mut app = super::App::new(
            crate::model::Model::default(),
            crate::persist::UiState::default(),
            true,
            None,
        );
        let id = iced::window::Id::unique();
        app.sidebar = false;
        app.resized_window(id, Size::new(700.0, 500.0));
        app.toggle_sidebar();
        assert!(app.layers.sidebar());
        assert!(!app.sidebar);
        app.resized_window(id, Size::new(900.0, 650.0));
        assert!(!app.layers.sidebar());
        app.toggle_sidebar();
        assert!(app.sidebar);
    }
}
