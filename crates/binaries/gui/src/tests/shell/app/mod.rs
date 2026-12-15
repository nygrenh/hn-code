//! Shell state driven through messages, over demo and empty client-state snapshots.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::TranscriptEntry;
use iced::widget::text_editor;

use crate::app::{App, CommandId, Message};
use crate::dock::{Dir, Pane, Target, Zone};
use crate::model::Model;
use crate::palette::Cmd;
use crate::persist::{SetupProgress, UiState};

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

fn undo(app: &mut App) {
    let token = app.undo.as_ref().expect("undo action").token;
    drop(app.update(Message::Undo(token)));
}

#[test]
fn stale_undo_token_cannot_consume_a_replacement_action() {
    let mut app = demo_app();
    drop(app.update(Message::SaveLayout));
    drop(app.update(Message::Command(CommandId::DeleteLayout(0))));
    let stale = app.undo.as_ref().unwrap().token;
    drop(app.update(Message::SaveLayout));
    drop(app.update(Message::Command(CommandId::DeleteLayout(0))));
    let current = app.undo.as_ref().unwrap().token;
    assert_ne!(stale, current);

    drop(app.update(Message::Undo(stale)));
    assert_eq!(app.undo.as_ref().map(|undo| undo.token), Some(current));
    assert!(app.saved_layouts.is_empty());
    drop(app.update(Message::Undo(current)));
    assert_eq!(app.saved_layouts.len(), 1);
}

#[test]
fn archive_undo_requires_nonreplayed_result_and_live_owner_list() {
    use client_state::view::{IntentId, IntentReply, Replayed};

    let mut app = demo_app();
    let mut project = app.model.list.projects[0].clone();
    let project_id = IntentId::new(1);
    app.pending_archive(
        project_id,
        crate::app::PendingArchive::Project(project.clone()),
    );
    project.archived = true;
    project.revision += 1;
    app.archive_finished(
        project_id,
        Some(&IntentReply::Project(project.clone(), Replayed::Yes)),
    );
    assert!(!app.pending_archives.contains_key(&project_id));

    app.pending_archive(
        project_id,
        crate::app::PendingArchive::Project(app.model.list.projects[0].clone()),
    );
    app.archive_finished(
        project_id,
        Some(&IntentReply::Project(project, Replayed::No)),
    );
    assert!(app.undo.is_none());
    assert!(app.pending_archives.contains_key(&project_id));

    let before = app.model.list.sessions[0].clone();
    let mut archived = before.clone();
    archived.archived = true;
    let session_id = IntentId::new(2);
    app.pending_archive(session_id, crate::app::PendingArchive::Session(before));
    app.archive_finished(
        session_id,
        Some(&IntentReply::Session(archived, Replayed::No)),
    );
    assert!(app.undo.is_none());
    assert!(app.pending_archives.contains_key(&session_id));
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
    assert_eq!(tools, 5);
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
fn workspace_capture_and_restore_keep_exact_composer_text() {
    let mut app = demo_app();
    let active = app.active.unwrap();
    let text = "👩‍🔬 e\u{301} 路徑\n\n trailing space \t\n";
    app.input = text_editor::Content::with_text(text);

    let state = app.capture_ui_state();
    assert_eq!(
        state
            .workspace
            .composer_drafts
            .iter()
            .find(|draft| draft.session == active)
            .map(|draft| draft.text.as_str()),
        Some(text)
    );

    let restored = App::new(app.model.as_ref().clone(), state, true, None);
    assert_eq!(restored.active, Some(active));
    assert_eq!(restored.input.text(), text);
}

#[test]
fn composer_mode_and_model_survive_a_restart() {
    use crate::projects::{CatalogMsg, ModeChoice};
    let mut app = demo_app();
    let active = app.active.unwrap();
    drop(app.update(Message::Catalog(CatalogMsg::PickMode(
        active,
        ModeChoice::Mode(client_state::view::Mode::Plan),
    ))));
    let state = app.capture_ui_state();
    assert_eq!(state.workspace.composer_overrides.len(), 1);
    let restored = App::new(app.model.as_ref().clone(), state, true, None);
    assert_eq!(
        restored.catalog.overrides(active).mode,
        Some(client_state::view::Mode::Plan)
    );
    // Choosing the session default again leaves nothing to keep.
    drop(app.update(Message::Catalog(CatalogMsg::PickMode(
        active,
        ModeChoice::Default(None),
    ))));
    assert!(
        app.capture_ui_state()
            .workspace
            .composer_overrides
            .is_empty()
    );
}

#[test]
fn restored_selection_waits_for_its_session_and_respects_user_selection() {
    let full = crate::demo::model().unwrap();
    let saved = full.list.sessions[0].id;
    let other = full.list.sessions[1].id;
    let mut partial = full.clone();
    partial.list.sessions.retain(|row| row.id != saved);
    let mut state = UiState::default();
    state.workspace.active_session = Some(saved);

    let mut app = App::new(partial.clone(), state.clone(), true, None);
    drop(app.update(Message::Snapshot(std::sync::Arc::new(partial.clone()))));
    assert_eq!(app.active, None);
    assert_eq!(app.capture_ui_state().workspace.active_session, Some(saved));
    drop(app.update(Message::Snapshot(std::sync::Arc::new(full.clone()))));
    assert_eq!(app.active, Some(saved));

    let mut app = App::new(partial, state, true, None);
    drop(app.update(Message::SelectSession(other)));
    drop(app.update(Message::Snapshot(std::sync::Arc::new(full))));
    assert_eq!(app.active, Some(other));
}

#[test]
fn setup_preferences_survive_app_binding() {
    let model = crate::demo::model().unwrap();
    let master = model.newest().unwrap().master();
    let mut state = UiState::default();
    state.workspace.selected_setup_master = Some(master);
    state.workspace.checklist_dismissed = true;
    state.workspace.setup.push(SetupProgress {
        master,
        skipped: vec![crate::onboarding::Step::Project],
        completed: true,
    });

    let app = App::new(model, state, true, None);
    let saved = app.capture_ui_state();
    assert_eq!(saved.workspace.selected_setup_master, Some(master));
    assert!(saved.workspace.checklist_dismissed);
    assert_eq!(saved.workspace.setup.len(), 1);
    assert_eq!(saved.workspace.setup[0].master, master);
    assert!(saved.workspace.setup[0].completed);
    assert_eq!(
        saved.workspace.setup[0].skipped,
        [crate::onboarding::Step::Project]
    );
}

#[test]
fn restoring_a_local_copy_keeps_it_and_targets_its_session() {
    let mut app = demo_app();
    let session = app.active.unwrap();
    let id = app.workspace.allocate_recovery_id().unwrap();
    app.workspace
        .recovered_messages
        .push(crate::persist::RecoveredMessage {
            id,
            session,
            text: "recover me\nwith exact spacing  ".into(),
        });
    app.input = text_editor::Content::new();

    app.input = text_editor::Content::with_text("  ");
    drop(app.update(Message::RestoreRecovered(id)));
    assert_eq!(app.input.text(), "  ");
    app.input = text_editor::Content::new();
    drop(app.update(Message::RestoreRecovered(id)));

    assert_eq!(app.active, Some(session));
    assert_eq!(app.input.text(), "recover me\nwith exact spacing  ");
    assert_eq!(app.workspace.recovered_messages.len(), 1);
    assert_eq!(app.recovered_session(id), Some(session));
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
    app.shown[Pane::Queue] = true;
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
fn production_delete_layout_command_restores_named_layout_once() {
    let mut app = demo_app();
    drop(app.update(Message::SaveLayout));
    app.saved_layouts[0].name = "Review layout".into();
    let before = app.saved_layouts.clone();

    drop(app.update(Message::Command(CommandId::DeleteLayout(0))));
    assert!(app.saved_layouts.is_empty());
    assert_eq!(
        app.undo.as_ref().map(|undo| undo.label.as_str()),
        Some("Layout deleted · Review layout")
    );
    let token = app.undo.as_ref().unwrap().token;
    undo(&mut app);
    assert_eq!(app.saved_layouts, before);
    drop(app.update(Message::Undo(token)));
    assert_eq!(app.saved_layouts, before);
}

#[test]
fn stale_layout_index_does_not_remove_or_offer_undo() {
    let mut app = demo_app();
    drop(app.update(Message::SaveLayout));
    let before = app.saved_layouts.clone();
    drop(app.update(Message::Command(CommandId::DeleteLayout(8))));
    assert_eq!(app.saved_layouts, before);
    assert!(app.undo.is_none());
}

#[test]
fn production_reset_layout_command_restores_exact_tree_and_visibility() {
    let mut app = demo_app();
    drop(app.update(Message::TogglePane(Pane::Queue)));
    drop(app.update(Message::PaneMaximize(Pane::Activity)));
    let tree = app.layout.clone();
    let shown = app.shown;
    let active = app.active_pane;
    let maximized = app.maximized;

    drop(app.update(Message::Command(CommandId::ResetLayout)));
    assert_eq!(app.maximized, None);
    undo(&mut app);
    assert_eq!(app.layout, tree);
    assert_eq!(app.shown, shown);
    assert_eq!(app.active_pane, active);
    assert_eq!(app.maximized, maximized);
}

#[test]
fn settings_reset_undo_is_invalidated_by_a_later_setting_edit() {
    let mut app = demo_app();
    drop(
        app.update(Message::Settings(crate::settings::SettingsMsg::Accent(
            crate::settings::Accent::Teal,
        ))),
    );
    let before = app.settings;
    drop(app.update(Message::Settings(crate::settings::SettingsMsg::Reset)));
    drop(
        app.update(Message::Settings(crate::settings::SettingsMsg::Theme(
            crate::settings::ThemeMode::Light,
        ))),
    );
    let changed = app.settings;
    undo(&mut app);
    assert_eq!(app.settings, changed);
    assert_ne!(app.settings, before);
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
fn pane_menu_explains_unfinished_panes_and_selection_opens_the_pane() {
    let mut app = demo_app();
    drop(app.update(Message::PaneMenu));
    let editor_index = Pane::Editor.index();
    let id = app.layers.focus_key().unwrap();
    drop(app.choices_update(crate::app::layers::ChoiceMsg::Pick(id, editor_index)));
    assert_eq!(app.active_pane, Pane::Editor);
    assert!(
        Pane::Editor
            .coming_soon()
            .unwrap()
            .starts_with("Coming soon:")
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
