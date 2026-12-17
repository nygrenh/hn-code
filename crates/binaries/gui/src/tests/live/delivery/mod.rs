//! Transcript delivery is visible before a history or queue subscription.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;
use std::time::{Duration, Instant};

use client_runtime::re_exports::{ClientRegistry, MasterState, RegistryRecord};
use client_runtime::{ClientRuntime, MasterKey, MemoryRegistry, RuntimeConfig, RuntimeStores};
use client_state::re_exports::{DeviceId, SessionId, Timestamp};
use client_state::view::{Delivery, Intent, Mutation, Q};
use iced::advanced::widget::Id;
use iced::{Event, Size, mouse};
use iced_runtime::user_interface::{Cache, UserInterface};

use crate::app::{App, Message};
use crate::model::Model;
use crate::persist::UiState;

use super::attention::{Inspect, input, renderer};
mod recovery;

const STEP: Duration = Duration::from_secs(8);
const MESSAGE: &str = "First offline message 👩‍🔬\n第二行";
const SIZE: Size = Size::new(700.0, 620.0);

/// Builds an offline shell with two identical sends and no followed streams.
pub(in crate::tests) async fn offline_sends() -> App {
    offline_sends_with_outbox(None).await
}

/// Builds the offline shell with an optional persistent outbox fixture.
pub(in crate::tests) async fn offline_sends_with_outbox(
    outbox: Option<Arc<dyn client_state::OutboxStore>>,
) -> App {
    let dir = tempfile::tempdir().expect("private temporary key directory");
    let keys = Arc::new(key_store::FileKeyStore::open(dir.path().join("keys")).unwrap());
    let registry = Arc::new(MemoryRegistry::new());
    let key = MasterKey::from_bytes([62; 32]);
    let master = key.master_id();
    registry
        .upsert_master(&RegistryRecord {
            master_key: *key.as_bytes(),
            label: "Offline fixture".into(),
            endpoints: vec!["127.0.0.1:9".into()],
            credential_alias: client_runtime::KeyStoreCredentials::alias(master)
                .as_str()
                .into(),
            device_id: DeviceId::from_bytes([7; 32]),
            auto_connect: false,
            state: MasterState::Active,
            added_at: Timestamp::UNIX_EPOCH,
            last_ready_at: None,
        })
        .unwrap();
    let (runtime, _events) = tokio::time::timeout(
        STEP,
        ClientRuntime::start(
            RuntimeConfig::default(),
            keys,
            RuntimeStores {
                registry: Some(registry),
                outbox,
                ..RuntimeStores::default()
            },
        ),
    )
    .await
    .expect("runtime starts within its deadline")
    .unwrap();
    let mut handle = runtime.handle();
    let session = Q::new(master, SessionId::from_bytes([39; 16]));
    let snapshot = tokio::time::timeout(STEP, async {
        let first = handle
            .intent(Intent::Mutate(Mutation::SendTurn {
                session,
                markdown: MESSAGE.into(),
                overrides: client_state::view::TurnOverrides::default(),
                delivery: Delivery::NextTurn,
            }))
            .unwrap();
        let second = handle
            .intent(Intent::Mutate(Mutation::SendTurn {
                session,
                markdown: MESSAGE.into(),
                overrides: client_state::view::TurnOverrides::default(),
                delivery: Delivery::NextTurn,
            }))
            .unwrap();
        assert_ne!(first, second);
        loop {
            let snapshot = handle.changed().await.unwrap();
            if snapshot.master(master).is_some_and(|master| {
                master.outbox().iter().any(|row| row.intent == first)
                    && master.outbox().iter().any(|row| row.intent == second)
            }) {
                break snapshot;
            }
        }
    })
    .await;
    runtime
        .shutdown(Instant::now() + STEP)
        .await
        .expect("owner shuts down");
    let snapshot = snapshot.expect("both offline sends published");
    assert!(snapshot.queue(session).is_none());
    assert!(snapshot.session(session).is_none());
    let mut app = App::new(
        Model {
            snapshot,
            ..Model::default()
        },
        UiState::default(),
        true,
        None,
    );
    app.active = Some(session);
    app
}

#[tokio::test]
async fn two_identical_offline_sends_appear_inside_the_empty_transcript() {
    let app = offline_sends().await;
    let mut renderer = renderer();
    let mut ui = UserInterface::build(
        crate::conversation::view(&app, app.view_ctx()),
        SIZE,
        Cache::default(),
        &mut renderer,
    );
    let mut inspect = Inspect::default();
    ui.operate(&renderer, &mut inspect);
    assert!(
        inspect
            .scrolls
            .contains(&Id::new(crate::conversation::LIST_ID))
    );
    assert_eq!(
        inspect
            .text
            .iter()
            .filter(|text| text.contains("First offline message"))
            .count(),
        2
    );
    assert!(
        !inspect
            .text
            .iter()
            .any(|text| text == "Transcript not loaded")
    );
}

#[test]
fn copying_a_user_message_keeps_the_exact_unicode_and_existing_composer() {
    use client_state::view::{ContentView, TranscriptEntry};

    let (mut app, _) = super::connected();
    let session = app.active.expect("demo session");
    let model = Arc::make_mut(&mut app.model);
    let view = Arc::make_mut(
        model
            .transcripts
            .get_mut(&session)
            .expect("demo transcript"),
    );
    let first = Arc::make_mut(view.turns.first_mut().expect("first demo turn"));
    let user = first
        .entries
        .iter_mut()
        .find_map(|entry| match entry {
            TranscriptEntry::User(m) => Some(m),
            TranscriptEntry::Block(_) | TranscriptEntry::Tool(_) => None,
        })
        .expect("opening message");
    let copy_id = Id::from(format!(
        "copy-message:{}:{}:{}",
        session.master(),
        session.id(),
        user.message_id
    ));
    user.content = ContentView::Inline(MESSAGE.into());
    super::type_text(&mut app, "existing composer");

    // Control bounds are reported unscrolled.
    app.scroll.place(0.0);
    let mut renderer = renderer();
    let mut ui = UserInterface::build(
        crate::conversation::view(&app, app.view_ctx()),
        SIZE,
        Cache::default(),
        &mut renderer,
    );
    let mut inspect = Inspect::default();
    ui.operate(&renderer, &mut inspect);
    let bounds = inspect
        .controls
        .iter()
        .find_map(|(id, bounds)| (id.as_ref() == Some(&copy_id)).then_some(bounds))
        .expect("copy control of the edited message");
    let cursor = mouse::Cursor::Available(bounds.center());
    assert!(
        input(
            &mut ui,
            &mut renderer,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            cursor
        )
        .is_empty()
    );
    let messages = input(
        &mut ui,
        &mut renderer,
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        cursor,
    );
    assert!(matches!(messages.as_slice(), [Message::CopyText(text)] if &**text == MESSAGE));
    drop(ui);
    for message in messages {
        drop(app.update(message));
    }
    assert_eq!(app.input.text().trim(), "existing composer");
}
