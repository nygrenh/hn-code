//! Mode and model pickers come from what the master reported, and picks go
//! with every turn sent from the composer.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{MasterId, ProfileId};
use client_state::view::{
    Delivery, Intent, IntentFailure, IntentId, IntentReply, MasterInfoView, MasterPhase, Mode,
    Mutation, ProfileParams, ProfileView, ProviderView, Q, ReadRequest, TurnOverrides,
};

use crate::app::{App, Message};
use crate::profiles::ProfilesMsg;
use crate::projects::{CatalogMsg, ModeChoice, ProfileChoice};

use super::{cat, first_snapshot, read_reply, type_text};

fn profile(master: MasterId, n: u8, name: &str) -> ProfileView {
    ProfileView {
        id: Q::new(master, ProfileId::from_bytes([n; 16])),
        name: name.into(),
        provider: ProviderView::OpenAi,
        model: format!("{name}-model"),
        base_url: None,
        server: client_state::re_exports::ServerAddress::of_url("http://localhost:1")
            .expect("server"),
        params: ProfileParams::default(),
        has_secret: true,
        revision: 1,
    }
}

/// Answers the offer reads in `sent`.
fn answer_offers(app: &mut App, sent: &[(IntentId, Intent)], modes: &[Mode]) {
    let master = app.model.masters[0].id;
    for (_, intent) in sent {
        let Intent::Read(query) = intent else {
            continue;
        };
        let answer = match intent {
            Intent::Read(ReadRequest::ListProfiles(_)) => IntentReply::Profiles {
                profiles: vec![profile(master, 1, "fast"), profile(master, 2, "deep")],
                title_profile: None,
                servers: Vec::new(),
            },
            Intent::Read(ReadRequest::GetMasterInfo(_)) => {
                IntentReply::MasterInfo(Box::new(MasterInfoView {
                    id: master,
                    name: "demo".into(),
                    provider_kinds: vec![],
                    modes: modes.to_vec(),
                    tools: vec![],
                }))
            }
            _ => continue,
        };
        read_reply(app, query.clone(), Ok(answer));
    }
}

#[test]
fn a_ready_master_is_asked_for_profiles_and_modes_once_per_connection() {
    let (mut app, recorder, sent) = first_snapshot(crate::demo::model().unwrap());
    let master = app.model.masters[0].id;
    let reads: Vec<_> = sent
        .iter()
        .map(|(_, i)| i)
        // The demo's waiting write reads its diff as well.
        .filter(|i| {
            matches!(i, Intent::Read(_)) && !matches!(i, Intent::Read(ReadRequest::ReadBlob { .. }))
        })
        .collect();
    assert_eq!(
        reads,
        vec![
            &Intent::Read(ReadRequest::ListProfiles(master)),
            &Intent::Read(ReadRequest::GetMasterInfo(master)),
        ]
    );
    let model = Arc::clone(&app.model);
    drop(app.update(Message::Snapshot(Arc::clone(&model))));
    assert!(recorder.intents().is_empty(), "asked once while connected");
    let mut offline = (*model).clone();
    offline.masters[0].phase = MasterPhase::Disconnected;
    drop(app.update(Message::Snapshot(Arc::new(offline))));
    drop(app.update(Message::Snapshot(model)));
    assert_eq!(recorder.intents().len(), 2, "asked again after a reconnect");
}

#[test]
fn pickers_are_empty_until_the_master_answers_then_list_only_its_entries() {
    let (mut app, _recorder, sent) = first_snapshot(crate::demo::model().unwrap());
    assert!(app.mode_picker().0.is_empty(), "no hardcoded modes");
    assert!(app.profile_picker().0.is_empty(), "no hardcoded models");
    answer_offers(&mut app, &sent, &[Mode::Ask, Mode::Agent]);
    let (modes, selected) = app.mode_picker();
    assert_eq!(
        modes,
        vec![ModeChoice::Mode(Mode::Ask), ModeChoice::Mode(Mode::Agent)],
        "the session's own mode is one entry, not a second 'session' entry"
    );
    assert_eq!(selected, ModeChoice::Mode(Mode::Agent));
    let (profiles, selected) = app.profile_picker();
    let labels: Vec<_> = profiles.iter().map(ToString::to_string).collect();
    assert_eq!(
        labels,
        vec!["session model", "fast (fast-model)", "deep (deep-model)"]
    );
    assert_eq!(selected, ProfileChoice::Default);
    drop(app.view());
}

#[test]
fn picked_mode_and_model_go_with_sent_turns_until_reset() {
    let (mut app, recorder, sent) = first_snapshot(crate::demo::model().unwrap());
    answer_offers(&mut app, &sent, &[Mode::Plan, Mode::Agent]);
    let session = app.active.unwrap();
    let (modes, _) = app.mode_picker();
    let (profiles, _) = app.profile_picker();
    cat(&mut app, CatalogMsg::PickMode(session, modes[0]));
    cat(
        &mut app,
        CatalogMsg::PickProfile(session, profiles[2].clone()),
    );
    assert_eq!(app.profile_picker().1, profiles[2]);
    type_text(&mut app, "go");
    drop(app.update(Message::Send));
    let want = TurnOverrides {
        profile: Some(ProfileId::from_bytes([2; 16])),
        mode: Some(Mode::Plan),
    };
    assert_eq!(
        recorder.intents(),
        vec![Intent::Mutate(Mutation::SendTurn {
            session,
            markdown: "go".into(),
            overrides: want,
            delivery: Delivery::NextTurn,
        })]
    );
    cat(&mut app, CatalogMsg::PickMode(session, modes[1]));
    cat(
        &mut app,
        CatalogMsg::PickProfile(session, profiles[0].clone()),
    );
    assert_eq!(app.catalog.overrides(session), TurnOverrides::default());
}

#[test]
fn a_failed_offer_read_is_shown_once_and_retried_only_on_refresh_or_reconnect() {
    let (mut app, recorder, sent) = first_snapshot(crate::demo::model().unwrap());
    let master = app.model.masters[0].id;
    for (_, intent) in &sent {
        if let Intent::Read(query) = intent {
            read_reply(&mut app, query.clone(), Err(IntentFailure::Timeout));
        }
    }
    assert!(matches!(
        app.profile_count_remote(master).fetch,
        client_state::view::Fetch::Failed(IntentFailure::Timeout)
    ));
    let model = Arc::clone(&app.model);
    for _ in 0..3 {
        drop(app.update(Message::Snapshot(Arc::clone(&model))));
    }
    assert!(
        recorder.intents().is_empty(),
        "not retried on every snapshot"
    );
    assert!(app.feedback.is_empty(), "one notice");

    drop(app.update(Message::Profiles(ProfilesMsg::Refresh(master))));
    assert_eq!(
        recorder.intents().len(),
        2,
        "an explicit refresh reads again"
    );

    let mut offline = (*model).clone();
    offline.masters[0].phase = MasterPhase::Disconnected;
    drop(app.update(Message::Snapshot(Arc::new(offline))));
    drop(app.update(Message::Snapshot(model)));
    assert_eq!(recorder.intents().len(), 2, "a reconnect reads again");
}

#[test]
fn the_composer_chip_shows_the_rules_the_session_really_has() {
    use client_state::re_exports::RuleId;
    use client_state::view::{
        Permission, RuleMatcher, SessionDetailView, SessionRuleView, ToolEffect,
    };
    let (mut app, recorder, sent) = first_snapshot(crate::demo::model().unwrap());
    answer_offers(&mut app, &sent, &[Mode::Agent]);
    let session = app.active.unwrap();
    assert!(app.session_permissions().is_none(), "unknown until read");
    drop(app.update(Message::SelectSession(session)));
    assert!(
        recorder
            .take_all()
            .iter()
            .any(|(_, i)| *i == Intent::Read(ReadRequest::GetSession(session))),
        "selecting a session reads its rules"
    );
    let rule = |n, effect| SessionRuleView {
        id: RuleId::from_bytes([n; 16]),
        tool: "*".into(),
        effect,
        matcher: Some(RuleMatcher::Any),
        environment: None,
    };
    let detail = SessionDetailView {
        context: None,
        scratch_root: None,
        row: app.model.row(session).unwrap().clone(),
        mode: Mode::Agent,
        default_profile: None,
        active_leaf: None,
        approval_timeout: None,
        allow_rules: vec![
            rule(1, ToolEffect::WriteWorkspace),
            rule(2, ToolEffect::RunProcess),
        ],
    };
    read_reply(
        &mut app,
        ReadRequest::GetSession(session),
        Ok(IntentReply::SessionDetail(Box::new(detail))),
    );
    let now = app.session_permissions().unwrap();
    assert_eq!(now.edit, Permission::Allow);
    assert_eq!(now.run_commands, Permission::Allow);
    drop(app.view());
}

#[test]
fn snapshots_do_not_reread_the_session_rules() {
    let (mut app, recorder, sent) = first_snapshot(crate::demo::model().unwrap());
    answer_offers(&mut app, &sent, &[Mode::Agent]);
    app.open_active();
    drop(recorder.take_all());
    let model = Arc::clone(&app.model);
    for _ in 0..5 {
        drop(app.update(Message::Snapshot(Arc::clone(&model))));
    }
    assert!(
        !recorder
            .take_all()
            .iter()
            .any(|(_, i)| matches!(i, Intent::Read(ReadRequest::GetSession(_)))),
        "a snapshot must not read the rules again"
    );
}
