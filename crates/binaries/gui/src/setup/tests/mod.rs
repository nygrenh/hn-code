//! What Setup builds from its choices and when Start is blocked.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::StartBlock;
use client_state::view::{ContextWindow, LocalModelView, ProviderKind, WindowSource};

use crate::connection::SecretText;
use crate::folder_pick::Picked;

use super::spec::profile_name;
use super::{Detect, FoundState, KeyCheck, Setup, Source};

fn folder() -> Picked {
    Picked {
        path: "/work/web".into(),
        name: "web".into(),
        head: Some("main".into()),
    }
}

fn found(models: &[(&str, Option<u32>)]) -> Setup {
    Setup {
        detect: Detect::Found {
            url: "http://127.0.0.1:11434/v1".into(),
            state: FoundState::Listed {
                models: models
                    .iter()
                    .map(|(id, window)| LocalModelView {
                        id: (*id).into(),
                        context_window_tokens: *window,
                    })
                    .collect(),
                chosen: 0,
                open: false,
            },
        },
        folder: Some(folder()),
        ..Setup::default()
    }
}

#[test]
fn a_found_server_makes_a_profile_with_its_real_context_size() {
    let setup = found(&[("qwen2.5-coder", Some(32768))]);
    let profile = setup.profile().unwrap();
    assert_eq!(profile.model, "qwen2.5-coder");
    assert_eq!(
        profile.context,
        Some(ContextWindow {
            tokens: 32768,
            source: WindowSource::Server
        })
    );
    assert_eq!(profile.kind, ProviderKind::OpenAi);
    assert_eq!(
        profile.base_url.as_deref(),
        Some("http://127.0.0.1:11434/v1")
    );
    assert_eq!(setup.blocked(true), None);
}

#[test]
fn start_says_what_is_missing() {
    let mut setup = Setup::default();
    assert_eq!(setup.blocked(false), Some(StartBlock::NoMaster));
    assert_eq!(setup.blocked(true), Some(StartBlock::NoModel));
    setup.detect = Detect::Found {
        url: "http://127.0.0.1:30000/v1".into(),
        state: FoundState::NeedsKey(KeyCheck::Idle),
    };
    assert_eq!(setup.blocked(true), Some(StartBlock::NoKey));
    let mut setup = found(&[("m", None)]);
    setup.folder = None;
    assert_eq!(setup.blocked(true), Some(StartBlock::NoProject));
}

#[test]
fn a_service_needs_a_model_id_and_a_key_but_a_local_address_needs_no_key() {
    let mut setup = Setup {
        source: Source::Service(ProviderKind::OpenRouter),
        folder: Some(folder()),
        ..Setup::default()
    };
    assert_eq!(setup.blocked(true), Some(StartBlock::NoModelId));
    setup.model = "anthropic/claude-sonnet".into();
    assert_eq!(setup.blocked(true), Some(StartBlock::NoKey));
    setup.key = SecretText::new("sk-test".into());
    assert_eq!(setup.blocked(true), None);
    assert_eq!(setup.profile().unwrap().name, "claude-sonnet");
    setup.source = Source::Service(ProviderKind::OpenAi);
    setup.key = SecretText::default();
    assert_eq!(setup.blocked(true), Some(StartBlock::NoKey));
    setup.address = "http://localhost:9000/v1".into();
    assert_eq!(setup.blocked(true), None);
}

#[test]
fn the_key_never_shows_in_debug_output() {
    let mut setup = found(&[("m", None)]);
    setup.key = SecretText::new("sk-never-shown".into());
    assert!(!format!("{setup:?}").contains("sk-never-shown"));
}

#[test]
fn profile_names_are_the_last_path_segment_within_the_limit() {
    assert_eq!(profile_name("org/model-x"), "model-x");
    assert!(profile_name(&"a".repeat(500)).len() <= crate::profiles::MAX_PROFILE_NAME);
}

#[test]
fn waiting_says_what_is_happening() {
    let idle = client_present::setup_waiting(None, false);
    let starting = client_present::setup_waiting(None, true);
    let reaching = client_present::setup_waiting(Some("Home"), false);
    assert_eq!(idle.headline, "Where should hn-code run?");
    assert_eq!(starting.headline, "Starting hn-code on this computer");
    assert_eq!(reaching.headline, "Connecting to Home");
}

#[test]
fn every_start_block_has_a_reason_to_show() {
    for block in [
        StartBlock::NoMaster,
        StartBlock::NoModel,
        StartBlock::NoKey,
        StartBlock::NoModelId,
        StartBlock::NoProject,
    ] {
        assert!(!client_present::start_blocked(block).headline.is_empty());
    }
}
