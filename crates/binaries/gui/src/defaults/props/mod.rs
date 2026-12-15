//! What the defaults screen reads from the app.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::app::App;

use super::{Defaults, Props};

impl App {
    pub(crate) fn defaults_props(&self, screen: &Defaults) -> Props {
        Props {
            defaults: self.session_defaults(screen.master),
            models: self.profile_choices(screen.master),
            saving: screen.saving.is_some(),
            failure: screen.failure.clone(),
        }
    }
}
