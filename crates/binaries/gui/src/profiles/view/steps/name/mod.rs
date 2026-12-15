//! Step 6: what the profile is called.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::Element;

use crate::app::{App, Message};
use crate::ui::Ctx;
use crate::wizard::field;

use super::super::super::{Field, ProfileForm, ProfilesMsg, Step};
use super::super::input;
use super::super::page::shown;
use super::{intro, stack};

pub(super) fn body<'a>(app: &'a App, l: Ctx, form: &'a ProfileForm) -> Element<'a, Message> {
    let error = shown(app, form, Step::Name, Field::Name);
    let mut items = Vec::new();
    if form.wizard {
        items.push(intro(
            l,
            "You will pick the profile by this name when you start a session.",
        ));
    }
    items.push(field(
        l,
        "Profile name",
        form.wizard
            .then_some("Based on the model; change it if you like."),
        error,
        input(l, "name", &form.name, ProfilesMsg::Name).id("profile-name"),
    ));
    stack(l, items)
}
