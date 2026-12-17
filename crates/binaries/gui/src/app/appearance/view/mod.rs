//! The tokens a frame draws with.
use crate::prelude::*;

use std::time::Instant;

use iced::Theme;

use crate::app::App;
use crate::theme::Pal;
use crate::ui::Look;

impl App {
    pub(crate) fn pal(&self) -> Pal {
        self.appearance.pal(Instant::now())
    }

    /// Colours plus the size and motion knobs.
    pub(crate) fn look(&self) -> Look {
        let mut look = Look::new(self.pal(), &self.appearance.settings());
        look.reduce = self.appearance.reduce_motion();
        look.clock = self
            .clock
            .sample_at(client_state::re_exports::Timestamp::now().ok());
        look
    }

    pub(crate) fn theme(&self) -> Theme {
        self.pal().theme()
    }
}
