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
    drop(app.update(Message::Key(event)));
}

/// A shell with the masters pane, the projects dialog and settings open.
fn all_open() -> App {
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    drop(app.update(Message::Connection(ConnMsg::Open)));
    drop(app.update(Message::Catalog(CatalogMsg::Dialog(DialogMsg::Open))));
    drop(app.update(Message::Settings(SettingsMsg::Toggle)));
    assert!(app.settings_open() && app.catalog.dialog.is_some() && app.connection.open);
    app
}

#[test]
fn escape_closes_settings_then_the_projects_dialog_then_the_masters_pane() {
    let mut app = all_open();
    escape(&mut app);
    assert!(!app.settings_open());
    assert!(app.catalog.dialog.is_some() && app.connection.open);
    escape(&mut app);
    assert!(app.catalog.dialog.is_none());
    assert!(app.connection.open);
    escape(&mut app);
    assert!(!app.connection.open);
}

#[test]
fn escape_closes_the_palette_before_any_dialog_under_it() {
    let mut app = all_open();
    drop(app.update(Message::Palette(PaletteMsg::Toggle)));
    assert!(app.palette_open());
    escape(&mut app);
    assert!(!app.palette_open());
    assert!(app.settings_open() && app.catalog.dialog.is_some() && app.connection.open);
}

#[test]
fn escape_with_nothing_open_changes_nothing() {
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    escape(&mut app);
    assert!(!app.settings_open() && app.catalog.dialog.is_none() && !app.connection.open);
    assert!(app.notice.is_none());
}

#[test]
fn escape_on_the_masters_pane_forgets_the_pasted_invite() {
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    drop(app.update(Message::Connection(ConnMsg::Open)));
    drop(app.update(Message::Connection(ConnMsg::AddOpen)));
    let pasted = crate::connection::SecretText::new("tau://pair?code=x".into());
    drop(app.update(Message::Connection(ConnMsg::InviteText(pasted))));
    escape(&mut app);
    assert!(!app.connection.open);
    assert!(app.connection.add.uri.is_blank());
}

#[test]
fn escape_respects_wizard_overlay_and_keeps_inflight_confirmation_visible() {
    use crate::projects::wizard::{Kind, WizardMsg};
    let mut app = all_open();
    drop(app.update(Message::Profiles(crate::profiles::ProfilesMsg::Open)));
    app.wizard_update(WizardMsg::Open(Kind::Project));
    escape(&mut app);
    assert!(!app.settings_open());
    assert!(app.catalog.wizard.is_some() && app.profiles.is_some());
    app.catalog.wizard.as_mut().unwrap().pending = Some(client_state::view::IntentId::new(42));
    escape(&mut app);
    assert!(app.catalog.wizard.is_some());
    app.catalog.wizard.as_mut().unwrap().pending = None;
    escape(&mut app);
    assert!(app.catalog.wizard.is_none() && app.profiles.is_some());
    escape(&mut app);
    assert!(app.profiles.is_none());
}
