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
    app.apply_settings(crate::settings::Settings {
        reduce_motion: true,
        ..app.appearance.settings()
    });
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
    assert!(app.feedback.is_empty());
}

#[test]
fn escape_confirms_pasted_invite_discard_and_keeps_masters_open() {
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    app.apply_settings(crate::settings::Settings {
        reduce_motion: true,
        ..app.appearance.settings()
    });
    drop(app.update(Message::Connection(ConnMsg::Open)));
    drop(app.update(Message::Connection(ConnMsg::AddOpen)));
    let pasted = crate::connection::SecretText::new("hn-code://pair?code=x".into());
    drop(app.update(Message::Connection(ConnMsg::InviteText(pasted))));
    escape(&mut app);
    let stale = app.layers.focus_key().unwrap();
    assert_eq!(
        app.layers.confirmation(),
        Some(&crate::app::Confirmation::Discard)
    );
    assert!(app.layers.add_draft().unwrap().dirty());
    escape(&mut app);
    assert!(app.layers.confirmation().is_none());
    assert!(app.layers.add_draft().is_some());
    escape(&mut app);
    let current = app.layers.focus_key().unwrap();
    assert_ne!(stale, current);
    for message in [
        crate::app::ConfirmMsg::KeepEditing(stale),
        crate::app::ConfirmMsg::Discard(stale),
    ] {
        drop(app.update(Message::Confirm(message)));
        assert_eq!(app.layers.focus_key(), Some(current));
    }
    drop(app.update(Message::Confirm(crate::app::ConfirmMsg::Discard(current))));
    assert!(app.layers.add_draft().is_none());
    assert!(app.layers.masters());
}

#[test]
fn escape_closes_the_topmost_layer_first() {
    let mut app = all_open();
    drop(app.update(Message::Profiles(crate::profiles::ProfilesMsg::Open)));
    let master = client_state::re_exports::MasterId::from_bytes([1; 32]);
    app.layers
        .set_defaults(Some(crate::defaults::Defaults::new(master)));
    escape(&mut app);
    assert!(app.settings_open());
    assert!(app.layers.profiles().is_some());
    assert!(app.layers.defaults().is_none());
    escape(&mut app);
    assert!(app.layers.profiles().is_none());
}

#[test]
fn escape_closes_a_clean_environment_page_and_asks_about_typed_inputs() {
    use crate::environment::{EnvironmentMsg, EnvironmentPage};

    let mut app = App::new(Model::default(), UiState::default(), true, None);
    let project = client_state::view::Q::new(
        client_state::re_exports::MasterId::from_bytes([1; 32]),
        client_state::re_exports::ProjectId::from_bytes([1; 16]),
    );
    app.layers
        .set_environment(Some(EnvironmentPage::new(project)));
    drop(app.update(Message::Environment(EnvironmentMsg::Configure)));
    drop(app.update(Message::Environment(EnvironmentMsg::Inputs("nix".into()))));
    escape(&mut app);
    assert!(app.layers.confirmation().is_some());
    assert!(app.layers.environment().is_some());
    escape(&mut app);
    drop(app.update(Message::Environment(EnvironmentMsg::Back)));
    escape(&mut app);
    assert!(app.layers.environment().is_none());
}

#[test]
fn cancel_and_escape_share_dirty_checks_and_allow_reverted_input_to_close() {
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    drop(app.update(Message::Connection(ConnMsg::Open)));
    drop(app.update(Message::Connection(ConnMsg::AddOpen)));
    let owner = app.layers.focus_key().unwrap();
    let edit = |app: &mut App, value: &str| {
        let text = crate::connection::SecretText::new(value.into());
        drop(app.update(Message::Connection(ConnMsg::InviteText(text))));
    };
    edit(&mut app, "changed");
    drop(app.update(Message::FormCancel(owner)));
    assert_eq!(
        app.layers.confirmation(),
        Some(&crate::app::Confirmation::Discard)
    );
    escape(&mut app);
    assert_eq!(app.layers.focus_key(), Some(owner));
    escape(&mut app);
    assert_eq!(
        app.layers.confirmation(),
        Some(&crate::app::Confirmation::Discard)
    );
    escape(&mut app);
    edit(&mut app, "");
    drop(app.update(Message::FormCancel(owner)));
    assert!(app.layers.add_draft().is_none());
    assert!(app.layers.confirmation().is_none());
    assert!(app.layers.masters());
}

#[test]
fn stale_form_actions_cannot_save_or_close_a_replacement_owner() {
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    drop(app.update(Message::Connection(ConnMsg::Open)));
    let parent = app.layers.focus_key().unwrap();
    drop(app.update(Message::Connection(ConnMsg::AddOpen)));
    let stale = app.layers.focus_key().unwrap();
    drop(app.update(Message::FormCancel(stale)));
    drop(app.update(Message::Connection(ConnMsg::AddOpen)));
    let replacement = app.layers.focus_key().unwrap();
    assert_ne!(replacement, stale);
    assert_ne!(replacement, parent);

    drop(app.update(Message::FormCancel(stale)));
    drop(app.update(Message::FormAction {
        owner: stale,
        action: Box::new(Message::Connection(ConnMsg::AddCancel)),
    }));
    assert!(!app.complete_form(stale));
    assert_eq!(app.layers.focus_key(), Some(replacement));
    assert!(app.layers.add_draft().is_some());

    assert!(app.complete_form(replacement));
    assert_eq!(app.layers.focus_key(), Some(parent));
    assert!(app.layers.add_draft().is_none());
}

#[test]
fn a_completed_child_cannot_attach_to_a_replacement_parent() {
    use crate::app::Layer;
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    app.layers.set_masters(true);
    let first = app.layers.focus_key().unwrap();
    let child = app.layers.push_child(first, Layer::Sidebar).unwrap();
    assert!(app.layers.push_child(first, Layer::Sidebar).is_none());
    assert!(app.layers.close(first).is_some());
    app.layers.set_masters(true);
    let replacement = app.layers.focus_key().unwrap();
    assert_ne!(first, replacement);
    assert!(!app.complete_form(child));
    assert_eq!(app.layers.focus_key(), Some(replacement));
    let child = app.layers.push_child(replacement, Layer::Sidebar).unwrap();
    assert!(app.complete_form(child));
    assert_eq!(app.layers.focus_key(), Some(replacement));
}
