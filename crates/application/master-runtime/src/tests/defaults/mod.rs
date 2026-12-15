//! Saved defaults: applied in one create, and refused when they name a missing profile.
use crate::prelude::*;

use catalog::{CatalogEntity, Permission, SessionDefaults, SessionMode};
use tokio::time::timeout;
use work_queue::Effect;

use super::fixtures::{Env, WAIT, create, create_command, device, key, register, shutdown};

const COMMANDS: [Effect; 2] = [Effect::WriteWorkspace, Effect::RunProcess];

async fn created_rules(runtime: &crate::MasterRuntime, id: id_base::SessionId) -> Vec<Effect> {
    let readout = runtime.session_readout(id).await.expect("readout");
    let mut effects: Vec<Effect> = readout
        .allow_rules
        .iter()
        .map(|record| record.rule.effect)
        .collect();
    effects.sort();
    effects
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_master_creates_sessions_that_do_the_work_and_allow_edits_and_commands() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let mut command = create_command(&project, None);
    command.mode = None;
    let entry = timeout(WAIT, runtime.create_session(command, device(), key()))
        .await
        .expect("in time")
        .expect("create")
        .value;
    assert_eq!(entry.parts().summary.mode, SessionMode::Agent);
    let rules = created_rules(&runtime, entry.parts().session_id).await;
    assert_eq!(rules, COMMANDS);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn saved_defaults_set_mode_profile_and_rules_in_the_create() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let profile = super::fixtures::add_profile(&runtime, "main", None).await;
    runtime
        .set_session_defaults(SessionDefaults {
            mode: SessionMode::Plan,
            default_profile: Some(profile.parts().profile_id),
            edit: Permission::Ask,
            run_commands: Permission::Allow,
        })
        .await
        .expect("save");
    let mut command = create_command(&project, None);
    command.mode = None;
    let entry = timeout(WAIT, runtime.create_session(command, device(), key()))
        .await
        .expect("in time")
        .expect("create")
        .value;
    let parts = entry.parts();
    assert_eq!(parts.summary.mode, SessionMode::Plan);
    assert_eq!(
        parts.summary.default_profile,
        Some(profile.parts().profile_id)
    );
    assert_eq!(
        created_rules(&runtime, parts.session_id).await,
        [Effect::RunProcess]
    );
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_for_everything_creates_a_session_without_rules() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    runtime
        .set_session_defaults(SessionDefaults {
            edit: Permission::Ask,
            run_commands: Permission::Ask,
            ..SessionDefaults::initial()
        })
        .await
        .expect("save");
    let entry = create(&runtime, &project, None).await;
    assert!(
        created_rules(&runtime, entry.parts().session_id)
            .await
            .is_empty()
    );
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_explicit_mode_overrides_the_saved_one_but_keeps_the_saved_rules() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let entry = create(&runtime, &project, None).await;
    assert_eq!(entry.parts().summary.mode, SessionMode::Ask);
    assert_eq!(
        created_rules(&runtime, entry.parts().session_id).await,
        COMMANDS
    );
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn defaults_with_a_missing_profile_are_refused_and_nothing_changes() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let before = runtime.session_defaults().await.expect("read");
    let error = runtime
        .set_session_defaults(SessionDefaults {
            default_profile: Some(id_base::ProfileId::from_bytes([9; 16])),
            ..before
        })
        .await
        .expect_err("missing profile");
    assert!(format!("{error:?}").contains(&format!("{:?}", CatalogEntity::Profile)));
    assert_eq!(runtime.session_defaults().await.expect("read"), before);
    assert_eq!(before, SessionDefaults::initial());
    shutdown(runtime).await;
}
