//! Secrets never appear in server frames or logs (S3-2 §8.3, G-055).

use std::{
    io::Write,
    sync::{Arc, Mutex},
};

use protocol::{
    AddProfile, ClientBody, CreateInvite, ListProfiles, ProfileParamsW, ServerBody,
    SetProfileSecret, WireCodec, WriteOnlySecret,
};
use tracing_subscriber::{filter::LevelFilter, util::SubscriberInitExt};

use crate::{
    client::Client,
    fixture::{FAKE_KIND, Master, bounded},
    key,
};

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

async fn exercise(
    master: &Master,
    codec: WireCodec,
    secrets: [&[u8]; 2],
) -> (Vec<Vec<u8>>, Vec<u8>) {
    let [first, second] = secrets;
    let mut client = Client::paired(master, codec).await;
    let name = format!("secret-{codec:?}");
    let add = |name: &str, secret: &[u8]| {
        ClientBody::AddProfile(AddProfile {
            name: name.to_owned(),
            provider_kind: FAKE_KIND.to_owned(),
            model: String::from("m"),
            base_url: None,
            params: ProfileParamsW::default(),
            secret: Some(WriteOnlySecret::new(secret.to_vec())),
            idempotency_key: key(),
        })
    };
    let profile = match client.request(add(&name, first)).await {
        ServerBody::ProfileUpdated(updated) => updated.profile,
        other => panic!("profile not added: {other:?}"),
    };
    assert_eq!(profile.has_secret, protocol::HasSecret::Yes);
    // A conflicting add fails after reading the secret.
    assert!(matches!(
        client.request(add(&name, first)).await,
        ServerBody::WireError(_)
    ));
    let replaced = ClientBody::SetProfileSecret(SetProfileSecret {
        profile_id: profile.profile_id,
        secret: WriteOnlySecret::new(second.to_vec()),
        idempotency_key: key(),
    });
    assert!(matches!(
        client.request(replaced).await,
        ServerBody::ProfileUpdated(_)
    ));
    assert!(matches!(
        client
            .request(ClientBody::ListProfiles(ListProfiles {}))
            .await,
        ServerBody::ProfileList(_)
    ));
    let invite = match client
        .request(ClientBody::CreateInvite(CreateInvite {
            label: String::from("phone"),
            ttl_s: 600,
            idempotency_key: key(),
        }))
        .await
    {
        ServerBody::InviteCreated(created) => created,
        other => panic!("invite not created: {other:?}"),
    };
    assert!(
        !format!("{invite:?}").contains(&hex(invite.code.expose())),
        "Debug redacts the code"
    );
    (client.seen.clone(), invite.code.expose().to_vec())
}

#[tokio::test]
async fn provider_secrets_never_appear_in_frames_or_logs_and_invite_codes_never_in_logs() {
    let logs = Captured::default();
    let writer = logs.clone();
    let _guard = tracing_subscriber::fmt()
        .with_max_level(LevelFilter::TRACE)
        .with_writer(move || writer.clone())
        .finish()
        .set_default();
    bounded(async {
        let master = Master::start().await;
        let secrets: [&[u8]; 2] = [
            b"sk-test-FIRST-secret-0123456789",
            b"sk-test-SECOND-secret-9876543210",
        ];
        let mut codes = Vec::new();
        for codec in [WireCodec::Postcard, WireCodec::Json] {
            let (frames, code) = exercise(&master, codec, secrets).await;
            for frame in &frames {
                for secret in secrets {
                    assert!(
                        !contains(frame, secret),
                        "a frame carried a provider secret"
                    );
                    assert!(!contains(frame, hex(secret).as_bytes()));
                }
            }
            codes.push(code);
        }
        master.stop().await;
        let logs = logs.0.lock().unwrap().clone();
        assert!(!logs.is_empty(), "logs were captured");
        for secret in secrets {
            assert!(!contains(&logs, secret), "logs carried a provider secret");
        }
        for code in codes {
            assert!(!contains(&logs, &code));
            assert!(
                !contains(&logs, hex(&code).as_bytes()),
                "logs carried an invite code"
            );
        }
    })
    .await;
}
