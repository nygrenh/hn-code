//! Headless smoke test: a real loopback master, the GUI's client runtime, and
//! `App::update` driven by the runtime feed and its own tasks; no window.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Duration;

use client_state::re_exports::ProfileId;
use client_state::view::{
    BlockState, ContentView, CostView, Mode, ProviderKind, TranscriptEntry, TurnOutcome, TurnState,
    TurnView,
};
use httpmock::{Method::POST, MockServer};
use iced::Task;
use iced::futures::stream::{LocalBoxStream, SelectAll};
use iced::futures::{StreamExt, future};
use iced::widget::text_editor;
use iced_runtime::Action;
use tokio::time::{Instant, timeout, timeout_at};

use crate::app::{App, Message};
use crate::connection::{ConnMsg, SecretText};
use crate::live::{self, Live};
use crate::model::Model;
use crate::persist::UiState;
use crate::profiles::{KindChoice, ProfilesMsg};
use crate::projects::wizard::{Kind, Page, WizardMsg};
use crate::projects::{CatalogMsg, ModeChoice, ProfileChoice};
use crate::wizard::Nav;

use master::Master;

mod master;

/// Upper bound of one awaited step.
const STEP: Duration = Duration::from_secs(60);
const API_KEY: &str = "sk-smoke-secret";
const REPLY: &str = "Hello from the mock model.";

/// Billed cost the provider reports, in USD and pico-USD.
const COST: (&str, u64) = ("0.0000123", 12_300_000);

/// The reply as an OpenRouter SSE stream: a keep-alive comment, deltas, then
/// usage with cost on a final chunk that repeats `finish_reason`, and `[DONE]`.
fn sse_reply() -> String {
    let mut body = String::from(": OPENROUTER PROCESSING\n\n");
    for piece in ["Hello ", "from the ", "mock model."] {
        body.push_str(&format!(
            "data: {{\"model\":\"mock-model\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"{piece}\"}},\"finish_reason\":null}}]}}\n\n"
        ));
    }
    body.push_str(&format!(
        "data: {{\"model\":\"mock-model\",\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\n\
         data: {{\"model\":\"mock-model\",\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}],\
         \"usage\":{{\"prompt_tokens\":7,\"completion_tokens\":5,\"total_tokens\":12,\"cost\":{}}}}}\n\n\
         data: [DONE]\n\n",
        COST.0
    ));
    body
}

/// The shell with the runtime feed and every task `update` returned as inputs.
struct Harness {
    app: App,
    inbox: SelectAll<LocalBoxStream<'static, Message>>,
}

impl Harness {
    fn new(live: &Live) -> Self {
        let mut harness = Self {
            app: App::new(Model::default(), UiState::default(), true, None),
            inbox: SelectAll::new(),
        };
        harness.inbox.push(live::feed(live).boxed_local());
        harness.send(Message::Started(Ok(live.clone())));
        harness
    }

    /// Applies `message` and queues the task it returns.
    fn send(&mut self, message: Message) {
        let task = self.app.update(message);
        self.run(task);
    }

    /// Feeds a task's outputs back as messages; window and widget actions are dropped.
    fn run(&mut self, task: Task<Message>) {
        if let Some(stream) = iced_runtime::task::into_stream(task) {
            let outputs = stream.filter_map(|action| {
                future::ready(match action {
                    Action::Output(message) => Some(message),
                    _ => None,
                })
            });
            self.inbox.push(outputs.boxed_local());
        }
    }

    /// Applies incoming messages until `done` holds, within [`STEP`].
    async fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + STEP;
        while !done(self) {
            let next = timeout_at(deadline, self.inbox.next())
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for {what}; {:?}", self.app));
            let message = next.unwrap_or_else(|| panic!("the feed ended before {what}"));
            self.send(message);
        }
    }

    fn turn(&self) -> Option<&TurnView> {
        let session = self.app.active?;
        self.app.model.transcript(session)?.active_turns().last()
    }
}

/// Polls `done`, for local store writes the runtime makes off its event feed.
async fn eventually(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + STEP;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The turn's model text, joined from its completed inline blocks.
fn reply_text(turn: &TurnView) -> String {
    turn.entries
        .iter()
        .filter_map(|entry| match entry {
            TranscriptEntry::Block(block) => match &block.state {
                BlockState::Completed {
                    content: ContentView::Inline(text),
                    ..
                } => Some(text.as_str()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn gui_pairs_creates_a_session_and_sees_a_turn_complete_against_a_loopback_master() {
    let provider = MockServer::start_async().await;
    let completions = provider
        .mock_async(|when, then| {
            when.method(POST).path_suffix("/chat/completions");
            then.status(200)
                .header("content-type", "text/event-stream")
                .body(sse_reply());
        })
        .await;
    let root = tempfile::tempdir().unwrap();
    let master = Master::start(root.path()).await;
    let link = master.invite().await;
    let started = timeout(STEP, live::start(root.path().join("config")))
        .await
        .expect("runtime started in time");
    let live = started.unwrap();
    let mut h = Harness::new(&live);

    // Pair through the masters pane with the pasted link.
    h.send(Message::Connection(ConnMsg::AddOpen));
    h.send(Message::Connection(ConnMsg::ConnectMode(
        crate::connection::ConnectMode::Remote,
    )));
    h.send(Message::Connection(ConnMsg::InviteText(SecretText::new(
        link,
    ))));
    h.send(Message::Connection(ConnMsg::ConnectGo));
    h.until("the master to be ready", |h| {
        h.app
            .model
            .masters
            .iter()
            .any(|m| m.phase == client_state::view::MasterPhase::Ready)
    })
    .await;
    let row = h.app.model.masters[0].clone();

    // Register the project through the single-page form.
    let repo = master::repo(root.path());
    for message in [
        WizardMsg::Open(Kind::Project),
        WizardMsg::Master(row.id),
        WizardMsg::Folder(repo.to_str().unwrap().into()),
        WizardMsg::Name("smoke".into()),
        WizardMsg::Nav(Nav::Primary),
    ] {
        h.send(Message::Catalog(CatalogMsg::Wizard(message)));
    }
    h.until("the project", |h| !h.app.model.list.projects.is_empty())
        .await;
    let project = h.app.model.list.projects[0].id;
    // A model profile pointing at the fake provider, from the profile screen.
    h.send(Message::Profiles(ProfilesMsg::Open));
    let list_owner = h.app.layers.profile_owner().unwrap();
    h.send(Message::Profiles(ProfilesMsg::Add(list_owner)));
    let form_owner = h.app.layers.profile_owner().unwrap();
    for message in [
        ProfilesMsg::Name("mock".into()),
        ProfilesMsg::Kind(KindChoice(ProviderKind::OpenRouter, "OpenRouter".into())),
        ProfilesMsg::Model("mock-model".into()),
        ProfilesMsg::BaseUrl(provider.base_url()),
        ProfilesMsg::Secret(SecretText::new(API_KEY.into())),
    ] {
        h.send(Message::Profiles(ProfilesMsg::InForm(
            form_owner,
            Box::new(message),
        )));
    }
    h.until("the provider choices", |h| {
        h.app.provider_kinds_remote(Some(row.id)).value.is_some()
    })
    .await;
    let steps = h.app.layers.profiles().unwrap().steps.len();
    for _ in 0..steps {
        h.send(Message::Profiles(ProfilesMsg::InForm(
            form_owner,
            Box::new(ProfilesMsg::Nav(Nav::Primary)),
        )));
    }
    h.until("the profile and its key", |h| {
        h.app
            .catalog
            .offers
            .get(&row.id)
            .is_some_and(|o| o.profiles.iter().any(|p| p.name == "mock" && p.has_secret))
    })
    .await;
    let form = h.app.layers.take_profiles().unwrap();
    assert!(!form.wizard && form.secret.is_blank() && !format!("{form:?}").contains(API_KEY));
    let profile: ProfileId = *h.app.catalog.offers[&row.id]
        .profiles
        .iter()
        .find(|p| p.name == "mock")
        .unwrap()
        .id
        .id();
    h.until("the refreshed profile list", |h| {
        h.app
            .profile_count_remote(row.id)
            .value
            .is_some_and(|count| count > 0)
    })
    .await;
    h.send(Message::Catalog(CatalogMsg::NewSession(project)));
    let next = || WizardMsg::Nav(Nav::Primary);
    if h.app.layers.wizard().unwrap().page() == Page::Project {
        h.send(Message::Catalog(CatalogMsg::Wizard(next())));
    }
    for message in [
        WizardMsg::Profile(ProfileChoice::Profile(profile, "mock".into())),
        next(),
        next(),
        next(),
        next(),
        next(),
        next(),
    ] {
        h.send(Message::Catalog(CatalogMsg::Wizard(message)));
    }
    h.until("the new session to be active", |h| {
        h.app.active.is_some_and(|s| h.app.model.row(s).is_some())
    })
    .await;
    let session = h.app.active.unwrap();

    // Give the session an explicit title so the background title generator
    // does not consume the chat mock; this smoke asserts exactly one user turn.
    for message in [
        CatalogMsg::StartRename(session),
        CatalogMsg::RenameInput("Smoke conversation".into()),
        CatalogMsg::RenameSubmit,
    ] {
        h.send(Message::Catalog(message));
    }
    h.until("the explicit title", |h| {
        h.app
            .model
            .row(session)
            .is_some_and(|r| r.title == "Smoke conversation")
    })
    .await;

    // Edit the live session policy on its single page.
    h.until("the opened policy", |h| {
        h.app.model.transcript(session).is_some()
    })
    .await;
    h.send(Message::Catalog(CatalogMsg::Wizard(WizardMsg::Open(
        Kind::Settings(session),
    ))));
    h.until("editable session settings", |h| {
        h.app
            .layers
            .wizard()
            .is_some_and(|form| form.existing.is_some())
    })
    .await;
    for message in [
        WizardMsg::Mode(Mode::Plan),
        WizardMsg::Wait(crate::projects::wizard::Wait::Seconds),
        WizardMsg::WaitSeconds("60".into()),
        next(),
    ] {
        h.send(Message::Catalog(CatalogMsg::Wizard(message)));
    }
    h.until("settings saved", |h| h.app.layers.wizard().is_none())
        .await;
    h.until("the updated session policy", |h| {
        h.app
            .model
            .transcript(session)
            .is_some_and(|v| v.mode == Mode::Plan)
    })
    .await;

    // Pick ask mode and the profile in the composer, then send.
    h.send(Message::Catalog(CatalogMsg::PickMode(
        session,
        ModeChoice::Mode(Mode::Ask),
    )));
    h.send(Message::Catalog(CatalogMsg::PickProfile(
        session,
        ProfileChoice::Profile(profile, "mock".into()),
    )));
    for c in "hi there".chars() {
        h.send(Message::Edit(text_editor::Action::Edit(
            text_editor::Edit::Insert(c),
        )));
    }
    h.send(Message::Send);
    assert!(h.app.input.text().trim().is_empty(), "the composer cleared");
    h.until("the turn to finish", |h| {
        h.turn()
            .is_some_and(|t| matches!(t.state, TurnState::Finished(_)))
    })
    .await;

    let turn = h.turn().unwrap().clone();
    let outcome = match &turn.state {
        TurnState::Finished(finish) => Some(finish.outcome),
        _ => None,
    };
    assert_eq!(outcome, Some(TurnOutcome::Completed), "{turn:?}");
    assert_eq!(turn.profile, Some(profile));
    assert_eq!(turn.mode, Mode::Ask);
    assert!(reply_text(&turn).contains(REPLY), "{turn:?}");
    assert_eq!(
        turn.usage.cost,
        Some(CostView::from_pico(COST.1)),
        "{turn:?}"
    );
    assert_eq!((turn.usage.input, turn.usage.output), (7, 5));
    assert!(h.app.notices.is_empty(), "{:?}", h.app.notices);
    completions.assert_async().await;
    drop(h.app.view());

    // Connect-on-start off, then remove the master; both land in `client.db`.
    let registry = live.registry();
    assert_eq!(
        registry.masters().unwrap().len(),
        1,
        "the pairing was stored"
    );
    h.send(Message::Connection(ConnMsg::AutoConnect(row.id, false)));
    h.until("auto-connect to be saved", |h| {
        h.app
            .connection
            .auto_connect
            .get(&row.id)
            .is_some_and(|t| !t.on && !t.saving)
    })
    .await;
    assert!(!registry.masters().unwrap()[0].auto_connect);
    h.send(Message::Connection(ConnMsg::RemoveAsk(row.id)));
    h.send(Message::Connection(ConnMsg::RemoveConfirm));
    h.until("the removal", |h| h.app.connection.removing.is_none())
        .await;
    let status = h
        .app
        .connection
        .feedback_wording()
        .map(|(_, wording)| crate::errors::wording_text(wording));
    assert!(
        status.as_deref().unwrap_or_default().starts_with("Removed"),
        "{status:?}"
    );
    assert!(h.app.connection.masters.is_empty());
    eventually("the registry entry to go", || {
        registry.masters().unwrap().is_empty()
    })
    .await;
    assert!(h.app.notices.is_empty(), "{:?}", h.app.notices);

    drop(h);
    timeout(STEP, live.shutdown())
        .await
        .expect("runtime stopped in time")
        .expect("runtime shut down cleanly");
    master.stop().await;
}
