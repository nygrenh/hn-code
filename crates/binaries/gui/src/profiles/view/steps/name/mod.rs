//! Step 6: what the profile is called.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::Element;

use crate::app::{App, Message};
use crate::ui::Look;
use crate::wizard::field;

use super::super::super::{Field, ProfileForm, ProfilesMsg, Step};
use super::super::input;
use super::super::page::shown;
use super::{intro, stack};

pub(super) fn body<'a>(app: &'a App, l: Look, form: &'a ProfileForm) -> Element<'a, Message> {
    let error = shown(app, form, Step::Name, Field::Name);
    stack(vec![
        intro(
            l,
            "Give this model a short name. You will pick it by this name when you start a session.",
        ),
        field(
            l,
            "Profile name",
            Some("Based on the model; change it if you like."),
            error,
            input(l, "name", &form.name, ProfilesMsg::Name),
        ),
    ])
}
