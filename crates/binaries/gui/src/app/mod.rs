//! The iced application shell.
use crate::prelude::*;

/// Main window title.
pub(crate) const TITLE: &str = "Tau";

#[derive(Debug, Default)]
pub(crate) struct App;

#[derive(Clone, Debug)]
pub(crate) enum Message {}

impl App {
    fn update(&mut self, message: Message) {
        match message {}
    }

    fn view(&self) -> iced::Element<'_, Message> {
        iced::widget::Space::new().into()
    }
}

/// Opens the main window and blocks until it closes.
///
/// # Errors
/// Returns [`ErrorKind::Window`] when the executor, window or graphics context cannot be created.
pub(crate) fn run() -> Result<(), Error> {
    iced::application(App::default, App::update, App::view)
        .title(TITLE)
        .run()
        .map_err(|error| gui_err!(Window, "window could not be opened", error))
}
