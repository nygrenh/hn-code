//! Where a control was when it last saw an event, so that its menu can open beside it.
use crate::prelude::*;

use std::sync::{Arc, Mutex, PoisonError};

use iced::Rectangle;

#[derive(Clone, Debug, Default)]
pub(crate) struct Spot(Arc<Mutex<Option<Rectangle>>>);

impl Spot {
    /// The bounds in window coordinates; `None` until it saw an event.
    pub(crate) fn bounds(&self) -> Option<Rectangle> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn set(&self, bounds: Rectangle) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(bounds);
    }
}
