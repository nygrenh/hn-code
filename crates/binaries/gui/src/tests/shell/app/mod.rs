//! Shell state driven through messages, over demo and empty client-state snapshots.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::TranscriptEntry;
use iced::widget::text_editor;

use crate::app::{App, Message};
use crate::dock::{Dir, Pane, Target, Zone};
use crate::model::Model;
use crate::palette::Cmd;
use crate::persist::UiState;

fn demo_app() -> App {
    App::new(
        crate::demo::model().unwrap(),
        UiState::default(),
        true,
        None,
    )
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        drop(app.update(Message::Edit(text_editor::Action::Edit(
            text_editor::Edit::Insert(c),
        ))));
    }
}

#[test]
fn demo_snapshots_use_client_state_view_types() {
    let model = crate::demo::model().unwrap();
    let first = model.newest().unwrap();
    let view = model.transcript(first).unwrap();
    assert_eq!(view.active_turns().count(), 2);
    let tools = view
        .active_turns()
        .flat_map(|t| &t.entries)
        .filter(|e| matches!(e, TranscriptEntry::Tool(_)))
        .count();
    assert_eq!(tools, 3);
    assert_eq!(model.sessions_in(model.list.projects[0].id).count(), 3);
}

#[test]
fn shell_views_build_for_demo_and_empty_state() {
    let mut app = demo_app();
    drop(app.view());
    let ids: Vec<_> = app.model.list.sessions.iter().map(|s| s.id).collect();
    for id in ids {
        drop(app.update(Message::SelectSession(id)));
        drop(app.view());
    }
    let empty = App::new(Model::default(), UiState::default(), false, None);
    assert!(empty.active.is_none());
    drop(empty.view());
}

#[test]
fn switching_sessions_keeps_each_draft() {
    let mut app = demo_app();
    let ids: Vec<_> = app.model.list.sessions.iter().map(|s| s.id).collect();
    let (a, b) = (ids[0], ids[1]);
    assert_eq!(app.active, Some(a));
    type_text(&mut app, "draft a");
    drop(app.update(Message::SelectSession(b)));
    assert_eq!(app.input.text().trim_end(), "");
    type_text(&mut app, "draft b");
    drop(app.update(Message::SelectSession(a)));
    assert_eq!(app.input.text().trim_end(), "draft a");
    drop(app.update(Message::SelectSession(b)));
    assert_eq!(app.input.text().trim_end(), "draft b");
}

#[test]
fn scroll_reports_drive_follow() {
    let mut app = demo_app();
    app.restore = false;
    drop(app.update(Message::ChatScrolled(500.0, 900.0)));
    assert!(app.follow);
    drop(app.update(Message::ChatScrolled(300.0, 900.0)));
    assert!(!app.follow);
    drop(app.update(Message::ChatScrolled(900.0, 900.0)));
    assert!(app.follow);
}

#[test]
fn the_last_visible_pane_cannot_be_hidden() {
    let mut app = demo_app();
    for k in Pane::ALL {
        app.shown[k] = k == Pane::Conversation;
    }
    drop(app.update(Message::TogglePane(Pane::Conversation)));
    assert!(app.shown[Pane::Conversation]);
    drop(app.update(Message::TogglePane(Pane::Queue)));
    assert!(app.shown[Pane::Queue]);
    drop(app.update(Message::TogglePane(Pane::Conversation)));
    assert!(!app.shown[Pane::Conversation]);
}

#[test]
fn dock_messages_change_the_tree_and_bump_the_version() {
    let mut app = demo_app();
    let v = app.layout_version;
    // Conversation | (Queue over Changes): move Conversation right swaps it with Queue.
    drop(app.update(Message::MovePane(Dir::Right)));
    assert!(app.layout_version > v);
    let mut leaves = Vec::new();
    app.layout.collect(&mut leaves);
    assert_eq!(leaves.first(), Some(&Pane::Queue));
    let before = app.next_split;
    let drop_on = Target::Outer(Zone::Bottom);
    drop(app.update(Message::DropPane(Pane::Queue, drop_on)));
    assert!(app.layout.is_valid());
    assert!(app.next_split > before);
}

#[test]
fn maximize_overrides_visibility() {
    let mut app = demo_app();
    drop(app.update(Message::PaneMaximize(Pane::Queue)));
    assert!(app.vis(Pane::Queue) && !app.vis(Pane::Conversation));
    assert_eq!(app.visible_count(), 1);
    drop(app.update(Message::PaneMaximize(Pane::Queue)));
    assert!(app.vis(Pane::Conversation));
}

#[test]
fn saved_layouts_get_unique_names_and_apply() {
    let mut app = demo_app();
    drop(app.update(Message::SaveLayout));
    drop(app.update(Message::SaveLayout));
    let names: Vec<_> = app.saved_layouts.iter().map(|l| l.name.clone()).collect();
    assert_eq!(names, vec!["Layout", "Layout 2"]);
    drop(app.update(Message::DeleteLayout(5)));
    assert_eq!(app.saved_layouts.len(), 2);
}

#[test]
fn palette_offers_sessions_and_never_hides_the_last_pane() {
    let mut app = demo_app();
    let entries = app.palette_entries();
    let sessions = entries
        .iter()
        .filter(|e| matches!(e.cmd, Cmd::Session(_)))
        .count();
    assert_eq!(sessions, app.model.list.sessions.len());
    app.maximized = Some(Pane::Conversation);
    let entries = app.palette_entries();
    assert!(
        !entries
            .iter()
            .any(|e| e.cmd == Cmd::TogglePane(Pane::Conversation))
    );
}

#[test]
fn palette_runs_the_selected_command_and_remembers_it() {
    let mut app = demo_app();
    drop(app.palette_update(crate::palette::PaletteMsg::Toggle));
    assert!(app.palette_open());
    drop(app.palette_update(crate::palette::PaletteMsg::Query("toggle sidebar".into())));
    let sidebar = app.sidebar;
    drop(app.palette_update(crate::palette::PaletteMsg::Submit));
    assert_ne!(app.sidebar, sidebar);
    assert_eq!(app.recent_cmds.first(), Some(&Cmd::ToggleSidebar));
    assert!(!app.palette_open());
}

#[test]
fn theme_toggle_switches_to_an_explicit_mode() {
    let mut app = demo_app();
    assert!(app.dark);
    drop(app.update(Message::ToggleTheme));
    assert!(!app.dark);
    assert_eq!(app.settings.theme, crate::settings::ThemeMode::Light);
}
