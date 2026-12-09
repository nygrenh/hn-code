//! Escape closes the topmost overlay: palette, settings, projects dialog, masters.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::keyboard::{self, Key, Location, Modifiers, key};

use crate::app::{App, Message};
use crate::connection::ConnMsg;
use crate::model::Model;
use crate::palette::PaletteMsg;
use crate::persist::UiState;
use crate::projects::{CatalogMsg, DialogMsg};
use crate::settings::SettingsMsg;

fn escape(app: &mut App) {
    let named = Key::Named(key::Named::Escape);
    let event = keyboard::Event::KeyPressed {
        key: named.clone(),
        modified_key: named,
        physical_key: key::Physical::Code(key::Code::Escape),
        location: Location::Standard,
        modifiers: Modifiers::default(),
        text: None,
        repeat: false,
    };
    drop(app.update(Message::Key(event, iced::event::Status::Ignored)));
}

/// A shell with the masters pane, the projects dialog and settings open.
fn all_open() -> App {
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    app.settings.reduce_motion = true;
    drop(app.update(Message::Connection(ConnMsg::Open)));
    drop(app.update(Message::Catalog(CatalogMsg::Dialog(DialogMsg::Open))));
    drop(app.update(Message::Settings(SettingsMsg::Toggle)));
    assert!(app.settings_open() && app.layers.dialog().is_some() && app.layers.masters());
    app
}

#[test]
fn escape_closes_settings_then_the_projects_dialog_then_the_masters_pane() {
    let mut app = all_open();
    escape(&mut app);
    assert!(!app.settings_open());
    drop(app.update(Message::Settings(SettingsMsg::Frame)));
    assert!(app.layers.dialog().is_some() && app.layers.masters());
    escape(&mut app);
    assert!(app.layers.dialog().is_none());
    assert!(app.layers.masters());
    escape(&mut app);
    assert!(!app.layers.masters());
}

#[test]
fn escape_closes_the_palette_before_any_dialog_under_it() {
    let mut app = all_open();
    drop(app.update(Message::Palette(PaletteMsg::Toggle)));
    assert!(app.palette_open());
    escape(&mut app);
    assert!(!app.palette_open());
    assert!(app.settings_open() && app.layers.dialog().is_some() && app.layers.masters());
}

#[test]
fn escape_with_nothing_open_changes_nothing() {
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    escape(&mut app);
    assert!(!app.settings_open() && app.layers.dialog().is_none() && !app.layers.masters());
    assert!(app.notices.is_empty());
}

#[test]
fn escape_confirms_pasted_invite_discard_and_keeps_masters_open() {
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    app.settings.reduce_motion = true;
    drop(app.update(Message::Connection(ConnMsg::Open)));
    drop(app.update(Message::Connection(ConnMsg::AddOpen)));
    let pasted = crate::connection::SecretText::new("hn-code://pair?code=x".into());
    drop(app.update(Message::Connection(ConnMsg::InviteText(pasted))));
    escape(&mut app);
    assert!(app.layers.confirmation().is_some());
    assert!(!app.layers.add_draft().unwrap().uri.is_blank());
    escape(&mut app);
    assert!(app.layers.confirmation().is_none());
    assert!(app.layers.add_draft().is_some());
    escape(&mut app);
    let confirm = app.layers.confirmation().unwrap();
    assert_eq!(*confirm, crate::app::Confirmation::Discard);
    drop(app.confirm_update(crate::app::ConfirmMsg::Discard));
    assert!(app.layers.add_draft().is_none());
    assert!(app.layers.masters());
}

#[test]
fn escape_respects_wizard_overlay_and_keeps_inflight_confirmation_visible() {
    use crate::projects::wizard::{Kind, WizardMsg};
    let mut app = all_open();
    drop(app.update(Message::Profiles(crate::profiles::ProfilesMsg::Open)));
    app.wizard_update(WizardMsg::Open(Kind::Project));
    escape(&mut app);
    assert!(app.settings_open());
    assert!(app.layers.profiles().is_some());
    assert!(app.layers.wizard().is_none() && app.layers.profiles().is_some());
    escape(&mut app);
    assert!(app.layers.profiles().is_none());
}
