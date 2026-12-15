//! Saved session defaults over the wire: a new master's defaults, save, and refusals.

use protocol::{
    ClientBody, CreateSession, ErrorCode, GetSession, GetSessionDefaults, Mode, Permission,
    RegisterProject, ServerBody, SessionDefaultsW, SetSessionDefaults, WireCodec,
};

use crate::{
    client::{Client, error},
    fixture::{Master, bounded},
    key,
};

async fn defaults(client: &mut Client) -> SessionDefaultsW {
    match client
        .request(ClientBody::GetSessionDefaults(GetSessionDefaults {}))
        .await
    {
        ServerBody::SessionDefaultsInfo(info) => info.defaults,
        other => panic!("expected defaults, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_master_defaults_to_doing_the_work_with_edits_and_commands_allowed() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        let initial = defaults(&mut client).await;
        assert_eq!(initial.mode, Mode::AGENT);
        assert_eq!(initial.default_profile, None);
        assert_eq!(initial.edit, Permission::ALLOW);
        assert_eq!(initial.run_commands, Permission::ALLOW);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn saved_defaults_are_returned_and_read_back_and_a_bad_value_is_refused() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        let wanted = SessionDefaultsW {
            mode: Mode::PLAN,
            default_profile: None,
            edit: Permission::ASK,
            run_commands: Permission::ASK,
        };
        let saved = client
            .request(ClientBody::SetSessionDefaults(SetSessionDefaults {
                defaults: wanted,
            }))
            .await;
        assert!(matches!(saved, ServerBody::SessionDefaultsInfo(info) if info.defaults == wanted));
        assert_eq!(defaults(&mut client).await, wanted);

        for bad in [
            SessionDefaultsW {
                mode: Mode::new(99),
                ..wanted
            },
            SessionDefaultsW {
                edit: Permission::new(99),
                ..wanted
            },
            SessionDefaultsW {
                default_profile: Some(id_base::ProfileId::from_bytes([7; 16])),
                ..wanted
            },
        ] {
            let refused = client
                .request(ClientBody::SetSessionDefaults(SetSessionDefaults {
                    defaults: bad,
                }))
                .await;
            let refused = error(refused);
            assert!(
                matches!(
                    refused.code,
                    ErrorCode::INVALID_REQUEST | ErrorCode::NOT_FOUND
                ),
                "{refused:?}"
            );
        }
        assert_eq!(
            defaults(&mut client).await,
            wanted,
            "refusals change nothing"
        );

        master.stop().await;
    })
    .await;
}

async fn create(client: &mut Client, project: id_base::ProjectId) -> ServerBody {
    client
        .request(ClientBody::CreateSession(CreateSession {
            project_id: project,
            title: None,
            policy: None,
            idempotency_key: key(),
        }))
        .await
}

async fn detail(client: &mut Client, session_id: id_base::SessionId) -> ServerBody {
    client
        .request(ClientBody::GetSession(GetSession { session_id }))
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_create_without_a_policy_takes_the_saved_defaults_in_one_request() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        let ServerBody::ProjectUpdated(project) = client
            .request(ClientBody::RegisterProject(RegisterProject {
                name: String::from("repo"),
                repo_path: master.repo.to_string_lossy().into_owned(),
                idempotency_key: key(),
            }))
            .await
        else {
            panic!("project not registered");
        };
        let ServerBody::SessionUpdated(created) =
            create(&mut client, project.project.project_id).await
        else {
            panic!("session not created");
        };
        let ServerBody::SessionDetail(detail_body) =
            detail(&mut client, created.session.session_id).await
        else {
            panic!("no detail");
        };
        assert_eq!(detail_body.policy.mode, Mode::AGENT);
        assert_eq!(detail_body.policy.allow_rules.len(), 2);

        let asking = SessionDefaultsW {
            mode: Mode::ASK,
            default_profile: None,
            edit: Permission::ASK,
            run_commands: Permission::ASK,
        };
        client
            .request(ClientBody::SetSessionDefaults(SetSessionDefaults {
                defaults: asking,
            }))
            .await;
        let ServerBody::SessionUpdated(second) =
            create(&mut client, project.project.project_id).await
        else {
            panic!("session not created");
        };
        let ServerBody::SessionDetail(detail_body) =
            detail(&mut client, second.session.session_id).await
        else {
            panic!("no detail");
        };
        assert_eq!(detail_body.policy.mode, Mode::ASK);
        assert!(detail_body.policy.allow_rules.is_empty());
        master.stop().await;
    })
    .await;
}
