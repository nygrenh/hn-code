//! `hn-code-master-endpoint` against a real runtime, SQLite adapters, transport and channel.
#![expect(
    clippy::panic,
    clippy::unwrap_used,
    clippy::large_futures,
    clippy::large_enum_variant,
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]

use id_base::{IdempotencyKey, SessionId};
use protocol::{
    ClientBody, CreateSession, EnqueueTurn, MessageContent, ProfileParamsW, RegisterProject,
    ServerBody, SessionPolicySpec, TurnItem, TurnOverrides,
};

use crate::{client::Client, fixture::Master};

mod admin;
mod admin_revoke;
mod adoption;
mod approvals;
mod backpressure;
mod blob_limits;
mod carry;
mod client;
mod conformance;
mod connections;
mod context_usage;
mod decode;
mod defaults;
mod devices;
mod e2e;
mod e2e_choices;
mod e2e_plans;
mod e2e_queue;
mod e2e_revoke;
mod e2e_summaries;
mod environments;
mod errors;
mod fixture;
mod handshake;
mod heartbeat;
mod lifecycle;
mod model_servers;
mod models;
mod plans;
mod profiles;
mod projects;
mod queue;
mod queue_feed;
mod requests;
mod scratch;
mod scripts;
mod secrets;
mod stall;
mod streaming;
mod subscriptions;
mod uploads;
mod workspace;
mod workspace_items;

pub(crate) fn key() -> IdempotencyKey {
    IdempotencyKey::random().unwrap()
}

/// Registers the fixture repository, adds a fake profile and creates a session using it.
pub(crate) async fn session(master: &Master, client: &mut Client) -> SessionId {
    session_in(master, client, protocol::Mode::ASK).await
}

/// As [`session`], in `mode`.
pub(crate) async fn session_in(
    master: &Master,
    client: &mut Client,
    mode: protocol::Mode,
) -> SessionId {
    // Fixture sessions ask first; the master's own default allows edits and commands.
    client
        .request(ClientBody::SetSessionDefaults(
            protocol::SetSessionDefaults {
                defaults: protocol::SessionDefaultsW {
                    mode,
                    default_profile: None,
                    edit: protocol::Permission::ASK,
                    run_commands: protocol::Permission::ASK,
                },
            },
        ))
        .await;
    let project = match client
        .request(ClientBody::RegisterProject(RegisterProject {
            name: String::from("repo"),
            repo_path: master.repo.to_string_lossy().into_owned(),
            idempotency_key: key(),
        }))
        .await
    {
        ServerBody::ProjectUpdated(updated) => updated.project.project_id,
        ServerBody::WireError(error) => match error.detail().unwrap() {
            Some(protocol::ErrorDetail::PreconditionFailed { current }) => {
                match protocol::PreconditionCurrent::from_open(&current).unwrap() {
                    Some(protocol::PreconditionCurrent::AlreadyRegistered(project)) => project,
                    other => panic!("project not registered: {other:?}"),
                }
            }
            other => panic!("project not registered: {other:?}"),
        },
        other => panic!("project not registered: {other:?}"),
    };
    let profile = match client
        .request(ClientBody::AddProfile(protocol::AddProfile {
            name: format!("fake-{}", key()),
            provider_kind: protocol::ProviderKindCode::OPENAI,
            model: String::from("fake-model"),
            base_url: None,
            params: ProfileParamsW::default(),
            openrouter: None,
            secret: None,
            idempotency_key: key(),
        }))
        .await
    {
        ServerBody::ProfileUpdated(updated) => updated.profile.profile_id,
        other => panic!("profile not added: {other:?}"),
    };
    match client
        .request(ClientBody::CreateSession(CreateSession {
            project_id: project,
            title: Some(String::from("test")),
            policy: Some(SessionPolicySpec {
                mode: Some(mode),
                default_profile: Some(profile),
            }),
            idempotency_key: key(),
        }))
        .await
    {
        ServerBody::SessionUpdated(updated) => updated.session.session_id,
        other => panic!("session not created: {other:?}"),
    }
}

pub(crate) fn turn(session: SessionId, markdown: &str) -> ClientBody {
    ClientBody::EnqueueTurn(EnqueueTurn {
        session_id: session,
        idempotency_key: key(),
        item: TurnItem {
            content: MessageContent::Inline {
                markdown: markdown.to_owned(),
            },
            attachments: Vec::new(),
            overrides: TurnOverrides::default(),
            delivery: protocol::Delivery::NextTurn,
        },
    })
}
