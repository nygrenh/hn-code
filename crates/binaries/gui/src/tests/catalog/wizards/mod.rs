//! The session settings form: validation, phases, recovery.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::{demo, reply};
use crate::app::{App, Message};
use crate::projects::wizard::{Preset, Wait, WizardMsg};
use crate::projects::{CatalogMsg, ProfileChoice};
use crate::wizard::Nav;
use client_state::re_exports::{ProfileId, RuleId};
use client_state::view::{
    ApprovalTimeoutChange, ClientEvent, Intent, IntentFailure, IntentId, IntentReply, IntentStatus,
    Mode, Mutation, ProfileChange, ProfileParams, ProfileView, ProviderView, Q, Replayed,
};

use client_state::view::{RuleMatcher, SessionDetailView, SessionRuleView, ToolEffect};

pub(super) fn send(app: &mut App, message: WizardMsg) {
    drop(app.update(Message::Catalog(CatalogMsg::Wizard(message))));
}

pub(super) fn go(app: &mut App, nav: Nav) {
    send(app, WizardMsg::Nav(nav));
}

pub(super) fn fail(app: &mut App, id: IntentId, failure: IntentFailure) {
    let status = IntentStatus::Failed(failure);
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status,
        action: None,
    })));
}

/// Offers one model and every mode, as a master reports them.
pub(super) fn ready(app: &mut App) -> ProfileChoice {
    let master = app.model.masters[0].id;
    let profile = ProfileId::from_bytes([0x51; 16]);
    app.catalog.requested.insert(master);
    let offers = app.catalog.offers.entry(master).or_default();
    offers.modes = vec![Mode::Ask, Mode::Plan, Mode::Agent];
    offers.profiles = vec![ProfileView {
        id: Q::new(master, profile),
        name: "Local model".into(),
        model: "mock-model".into(),
        provider: ProviderView::OpenAi,
        base_url: None,
        server: client_state::re_exports::ServerAddress::of_url("http://localhost:1")
            .expect("server"),
        params: ProfileParams::default(),
        has_secret: true,
        revision: 1,
    }];
    super::seed_offers(app, master);
    ProfileChoice::Profile(profile, "Local model (mock-model)".into())
}

#[test]
fn settings_wizard_blocks_a_no_op_and_sends_only_the_changed_fields() {
    let (mut app, recorder) = demo();
    ready(&mut app);
    let session = app.active.unwrap();
    send(&mut app, WizardMsg::Open(session));
    let id = read_id(&recorder);
    let detail = detail_with(&app, session, Vec::new());
    reply(&mut app, id, detail);
    let w = app.layers.wizard().unwrap();
    assert_eq!(
        app.wizard_blocked(w).as_deref(),
        Some("Nothing changed yet")
    );
    go(&mut app, Nav::Primary);
    assert!(recorder.take().is_empty());
    send(&mut app, WizardMsg::Wait(Wait::Seconds));
    send(&mut app, WizardMsg::WaitSeconds("bad".into()));
    let w = app.layers.wizard().unwrap();
    assert!(app.wizard_blocked(w).is_some());
    send(&mut app, WizardMsg::WaitSeconds("60".into()));
    drop(app.view());
    go(&mut app, Nav::Primary);
    let sent = recorder.take();
    assert_eq!(sent.len(), 1);
    assert!(matches!(&sent[0].1,
        Intent::MutateKeyed { mutation: Mutation::SetPolicy {
            session: target,
            mode: None,
            default_profile: ProfileChange::Keep,
            add_rules,
            remove_rules,
            approval_timeout: ApprovalTimeoutChange::Seconds(60),
        }, .. } if *target == session && add_rules.is_empty() && remove_rules.is_empty()
    ));
}

fn detail_with(
    app: &App,
    session: Q<client_state::re_exports::SessionId>,
    rules: Vec<SessionRuleView>,
) -> IntentReply {
    IntentReply::SessionDetail(Box::new(SessionDetailView {
        context: None,
        scratch_root: None,
        row: app.model.row(session).unwrap().clone(),
        mode: Mode::Ask,
        default_profile: None,
        active_leaf: None,
        approval_timeout: None,
        allow_rules: rules,
    }))
}

fn read_id(recorder: &super::Recorder) -> IntentId {
    let sent = recorder.take_all();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(matches!(sent[0].1, Intent::Read(_)));
    sent[0].0
}

#[test]
fn a_submitting_wizard_survives_escape_and_counts_at_close() {
    let (mut app, recorder) = demo();
    ready(&mut app);
    let session = app.active.unwrap();
    send(&mut app, WizardMsg::Open(session));
    let id = read_id(&recorder);
    let detail = detail_with(&app, session, Vec::new());
    reply(&mut app, id, detail);
    send(&mut app, WizardMsg::Wait(Wait::Seconds));
    send(&mut app, WizardMsg::WaitSeconds("60".into()));
    go(&mut app, Nav::Primary);
    assert!(app.layers.wizard().unwrap().busy());
    let owner = app.layers.focus_key();
    drop(app.update(Message::DismissLayer));
    assert_eq!(app.layers.focus_key(), owner);
    assert_eq!(
        app.unsaved(app.layers.top().unwrap()),
        crate::app::layers::Unsaved::Busy
    );
}

#[test]
fn the_commands_preset_allows_edits_and_commands_and_sends_both_rules() {
    let (mut app, recorder) = demo();
    ready(&mut app);
    let session = app.active.unwrap();
    send(&mut app, WizardMsg::Open(session));
    let id = read_id(&recorder);
    let detail = detail_with(&app, session, Vec::new());
    reply(&mut app, id, detail);
    drop(app.view());
    send(&mut app, WizardMsg::Preset(Preset::Commands));
    drop(app.view());
    go(&mut app, Nav::Primary);
    let sent = recorder.take();
    assert_eq!(sent.len(), 1);
    let Intent::MutateKeyed {
        mutation: Mutation::SetPolicy { add_rules, .. },
        ..
    } = &sent[0].1
    else {
        panic!("expected a policy change: {sent:?}");
    };
    let effects: Vec<_> = add_rules.iter().map(|rule| rule.effect).collect();
    assert_eq!(
        effects,
        [ToolEffect::WriteWorkspace, ToolEffect::RunProcess]
    );
    assert!(
        add_rules
            .iter()
            .all(|rule| rule.tool == "*" && rule.matcher == RuleMatcher::Any)
    );
}

#[test]
fn settings_wizard_lists_existing_rules_and_removes_the_marked_ones() {
    let (mut app, recorder) = demo();
    ready(&mut app);
    let session = app.active.unwrap();
    send(&mut app, WizardMsg::Open(session));
    let id = read_id(&recorder);
    let keep = RuleId::from_bytes([1; 16]);
    let drop_it = RuleId::from_bytes([2; 16]);
    let rule = |id| SessionRuleView {
        id,
        tool: "*".into(),
        effect: ToolEffect::RunProcess,
        matcher: Some(RuleMatcher::Any),
        environment: None,
    };
    let detail = detail_with(&app, session, vec![rule(keep), rule(drop_it)]);
    reply(&mut app, id, detail);
    drop(app.view());
    send(&mut app, WizardMsg::RuleToggle(drop_it));
    drop(app.view());
    go(&mut app, Nav::Primary);
    let sent = recorder.take();
    assert_eq!(sent.len(), 1);
    assert!(matches!(
        &sent[0].1,
        Intent::MutateKeyed { mutation: Mutation::SetPolicy { remove_rules, approval_timeout: ApprovalTimeoutChange::Keep, .. }, .. } if *remove_rules == vec![drop_it]
    ));
}

#[test]
fn a_failed_rules_read_shows_and_can_be_retried() {
    let (mut app, recorder) = demo();
    let session = app.active.unwrap();
    send(&mut app, WizardMsg::Open(session));
    let id = read_id(&recorder);
    fail(&mut app, id, IntentFailure::Timeout);
    assert!(app.layers.wizard().unwrap().rules_failed);
    send(&mut app, WizardMsg::ReloadRules);
    assert!(!app.layers.wizard().unwrap().rules_failed);
    assert_eq!(recorder.take_all().len(), 1);
}

#[test]
fn a_command_rule_added_under_a_captured_environment_holds_only_there() {
    use client_state::re_exports::EnvironmentIdentity;
    use client_state::view::{CapturePhase, EnvironmentSummaryView};

    let mut model = crate::demo::model().unwrap();
    let identity = EnvironmentIdentity::from_bytes([7; 32]);
    for project in &mut model.list.projects {
        project.environment = Some(EnvironmentSummaryView {
            revision: 3,
            captured: Some(identity),
            active: Some(identity),
            capture: CapturePhase::Idle,
        });
    }
    let (mut app, recorder) = super::app_with(model);
    drop(recorder.take_all());
    ready(&mut app);
    let session = app.active.unwrap();
    send(&mut app, WizardMsg::Open(session));
    let id = read_id(&recorder);
    let baseline = SessionRuleView {
        id: RuleId::from_bytes([1; 16]),
        tool: "*".into(),
        effect: ToolEffect::RunProcess,
        matcher: Some(RuleMatcher::Any),
        environment: None,
    };
    let detail = detail_with(&app, session, vec![baseline]);
    reply(&mut app, id, detail);
    send(&mut app, WizardMsg::Preset(Preset::Commands));
    drop(app.view());
    go(&mut app, Nav::Primary);
    let sent = recorder.take();
    let Some((
        _,
        Intent::MutateKeyed {
            mutation: Mutation::SetPolicy { add_rules, .. },
            ..
        },
    )) = sent.first()
    else {
        panic!("expected a policy change: {sent:?}");
    };
    let bound: Vec<_> = add_rules.iter().map(|rule| rule.environment).collect();
    assert_eq!(bound, [None, Some(identity)], "edits are not bound");
}
