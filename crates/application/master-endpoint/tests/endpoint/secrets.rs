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
    fixture::{Master, bounded},
    key,
};

#[derive(Clone, Default)]
pub(crate) struct Captured(pub(crate) Arc<Mutex<Vec<u8>>>);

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

pub(crate) fn contains(haystack: &[u8], needle: &[u8]) -> bool {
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
    name: &str,
    secrets: [&[u8]; 2],
) -> (Vec<Vec<u8>>, Vec<u8>) {
    let [first, second] = secrets;
    let mut client = Client::paired(master, codec).await;
    let add = |name: &str, secret: &[u8]| {
        ClientBody::AddProfile(AddProfile {
            name: name.to_owned(),
            provider_kind: protocol::ProviderKindCode::OPENAI,
            model: String::from("m"),
            base_url: None,
            params: ProfileParamsW::default(),
            openrouter: None,
            secret: Some(WriteOnlySecret::new(secret.to_vec())),
            idempotency_key: key(),
        })
    };
    let profile = match client.request(add(name, first)).await {
        ServerBody::ProfileUpdated(updated) => updated.profile,
        other => panic!("profile not added: {other:?}"),
    };
    assert_eq!(profile.has_secret, protocol::HasSecret::Yes);
    // A conflicting add fails after reading the secret.
    assert!(matches!(
        client.request(add(name, first)).await,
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
    // An unknown profile fails after decoding the secret.
    let unknown = ClientBody::SetProfileSecret(SetProfileSecret {
        profile_id: id_base::ProfileId::from_bytes([0x5a; 16]),
        secret: WriteOnlySecret::new(first.to_vec()),
        idempotency_key: key(),
    });
    assert!(matches!(
        client.request(unknown).await,
        ServerBody::WireError(_)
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
            let (frames, code) =
                exercise(&master, codec, &format!("secret-{codec:?}"), secrets).await;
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

/// base64url without padding, the JSON form of `WireBytes`.
fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for group in bytes.chunks(3) {
        let at = |index: usize| group.get(index).copied().unwrap_or(0);
        let word = u32::from_be_bytes([0, at(0), at(1), at(2)]);
        for index in 0..=group.len() {
            let shift = 18 - 6 * index;
            out.push(char::from(ALPHABET[((word >> shift) & 0x3f) as usize]));
        }
    }
    out
}

/// Every encoding a frame could carry a secret in.
fn forms(secret: &[u8]) -> [Vec<u8>; 3] {
    [
        secret.to_vec(),
        hex(secret).into_bytes(),
        base64url(secret).into_bytes(),
    ]
}

#[test]
fn base64url_matches_the_rfc_4648_vectors() {
    assert_eq!(base64url(b"f"), "Zg");
    assert_eq!(base64url(b"fo"), "Zm8");
    assert_eq!(base64url(b"foo"), "Zm9v");
    assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
}

#[test]
fn random_provider_secrets_never_appear_in_any_frame_or_log_in_either_codec() {
    use proptest::{
        prelude::*,
        test_runner::{Config, TestRunner},
    };
    let logs = Captured::default();
    let writer = logs.clone();
    let _guard = tracing_subscriber::fmt()
        .with_max_level(LevelFilter::TRACE)
        .with_writer(move || writer.clone())
        .finish()
        .set_default();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let master = runtime.block_on(Master::start_with(|parts| parts.pairing_attempts = 1_000));
    let secret = || proptest::collection::vec(any::<u8>(), 24..=96);
    let codec = prop_oneof![Just(WireCodec::Postcard), Just(WireCodec::Json)];
    let mut runner = TestRunner::new(Config {
        cases: 16,
        failure_persistence: None,
        ..Config::default()
    });
    let case = std::cell::Cell::new(0_u32);
    let result = runner.run(&(secret(), secret(), codec), |(first, second, codec)| {
        case.set(case.get() + 1);
        let name = format!("random-{}", case.get());
        let (frames, _code) = runtime.block_on(async {
            tokio::time::timeout(
                crate::fixture::WAIT,
                exercise(&master, codec, &name, [&first, &second]),
            )
            .await
            .expect("the scenario finished in time")
        });
        prop_assert!(!frames.is_empty());
        let logs = logs.0.lock().unwrap().clone();
        for secret in [&first, &second] {
            for form in forms(secret) {
                for frame in &frames {
                    prop_assert!(!contains(frame, &form), "a frame carried a provider secret");
                }
                prop_assert!(!contains(&logs, &form), "logs carried a provider secret");
            }
        }
        Ok(())
    });
    runtime.block_on(master.stop());
    result.unwrap();
}
