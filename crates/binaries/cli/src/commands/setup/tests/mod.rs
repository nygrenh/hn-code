//! Wizards driven by scripted keys against a fake master.
#![expect(
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]
use crate::prelude::*;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use client_runtime::re_exports::MasterId;
use client_state::re_exports::{ProfileId, ProjectId, SessionId};
use client_state::view::{
    LocalModelListStatus, LocalModelView, ModelParam, PageCursor, ProbedLocalModelsView,
};
use client_state::view::{
    ModelPricingView, ModelView, PriceView, ReasoningLevel, ReasoningRequirement,
    ReasoningSupportView,
};
use tui_wizard::{Backend, Input, Key, TermSize, Terminal, Wizard};
use zeroize::Zeroizing;

use super::driver::{Source, drive};
use super::facts::{
    Facts, NewProfile, NewSession, PolicyChange, PolicyFacts, ProfileRow, ProjectRow, SessionLite,
};
use super::flow::{Inputs, Kind, MasterChoice, Shared, build};
use super::host::SetupHost;
use super::ops::{ModelPage, Ops};
use crate::args::ProviderArg;

mod acceptance;
mod headless;
mod wizards;

/// Everything the fake master was asked, in order.
pub(super) type Log = Arc<Mutex<Vec<String>>>;

pub(super) struct FakeOps {
    pub(super) log: Log,
    pub(super) facts: Facts,
    pub(super) fail_session: usize,
    pub(super) fail_project: usize,
    /// Probes that fail before the master answers again.
    pub(super) down: usize,
    pub(super) local_status: LocalModelListStatus,
    pub(super) local_models: Vec<LocalModelView>,
    pub(super) auth_failures: usize,
}

pub(super) fn facts() -> Facts {
    Facts {
        master: MasterId::from_bytes([9; 32]),
        label: "This computer".to_owned(),
        local: true,
        device_name: "host".to_owned(),
        profiles: Vec::new(),
        projects: Vec::new(),
        sessions: Vec::new(),
    }
}

pub(super) fn profile_row() -> ProfileRow {
    ProfileRow {
        id: ProfileId::from_bytes([1; 16]),
        name: "main".to_owned(),
        model: "x/y".to_owned(),
    }
}

pub(super) fn project_row(path: &str) -> ProjectRow {
    ProjectRow {
        id: ProjectId::from_bytes([2; 16]),
        name: "app".to_owned(),
        path: path.to_owned(),
    }
}

pub(super) fn session_row() -> SessionLite {
    SessionLite {
        id: SessionId::from_bytes([3; 16]),
        project: ProjectId::from_bytes([2; 16]),
        title: "first".to_owned(),
        created: "2026-12-01 09:30 UTC".to_owned(),
    }
}

impl FakeOps {
    pub(super) fn new(facts: Facts) -> (Self, Log) {
        let log = Log::default();
        let ops = Self {
            log: Arc::clone(&log),
            facts,
            fail_session: 0,
            fail_project: 0,
            down: 0,
            local_status: LocalModelListStatus::Listed,
            local_models: vec![LocalModelView {
                id: "local/test-model".to_owned(),
                context_window_tokens: Some(32_768),
            }],
            auth_failures: 0,
        };
        (ops, log)
    }

    fn note(&self, line: String) {
        self.log
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(line);
    }
}

pub(super) fn model(id: &str, thinks: bool) -> ModelView {
    ModelView {
        id: id.to_owned(),
        name: id.to_owned(),
        context_length: Some(128_000),
        max_completion_tokens: None,
        pricing: ModelPricingView {
            prompt: PriceView::Free,
            completion: PriceView::Free,
            cache_read: None,
            cache_write: None,
            reasoning: None,
            request: None,
        },
        params: vec![ModelParam::Tools],
        reasoning: thinks.then(|| ReasoningSupportView {
            mandatory: ReasoningRequirement::Optional,
            efforts: vec![ReasoningLevel::Low, ReasoningLevel::High],
            budget: client_state::view::ReasoningBudgetSupport::Unsupported,
        }),
        input: Vec::new(),
        expires_on: None,
    }
}

impl Ops for FakeOps {
    async fn start_local(&mut self, invite: bool) -> Result<Option<Zeroizing<String>>, Error> {
        self.note(format!("start_local invite={invite}"));
        Ok(invite.then(|| Zeroizing::new("hn-code://pair?fake".to_owned())))
    }

    async fn pair(&mut self, _link: &str, device_name: &str) -> Result<String, Error> {
        self.note(format!("pair {device_name}"));
        Ok(self.facts.master.to_string())
    }

    async fn open(&mut self, _master: &str) -> Result<Facts, Error> {
        self.note("open".to_owned());
        Ok(self.facts.clone())
    }

    async fn catalogue(
        &mut self,
        _provider: ProviderArg,
        _after: Option<PageCursor>,
    ) -> Result<ModelPage, Error> {
        self.note("catalogue".to_owned());
        Ok(ModelPage {
            models: vec![model("a/one", true), model("b/two", false)],
            next: None,
            reset: false,
        })
    }

    async fn probe_local(
        &mut self,
        base_url: &str,
        secret: Option<&str>,
    ) -> Result<ProbedLocalModelsView, Error> {
        self.note(format!("probe_local {base_url} key={}", secret.is_some()));
        if self.auth_failures > 0 {
            self.auth_failures -= 1;
            return Ok(ProbedLocalModelsView {
                status: LocalModelListStatus::AuthenticationFailed,
                models: Vec::new(),
            });
        }
        Ok(ProbedLocalModelsView {
            status: self.local_status,
            models: self.local_models.clone(),
        })
    }

    async fn verify_local_profile(&mut self, profile: &ProfileRow) -> Result<bool, Error> {
        self.note(format!(
            "verify_local_profile {} {}",
            profile.name, profile.model
        ));
        Ok(true)
    }

    async fn rename_device(&mut self, name: &str) -> Result<(), Error> {
        self.note(format!("rename {name}"));
        Ok(())
    }

    async fn add_profile(&mut self, profile: &NewProfile) -> Result<ProfileRow, Error> {
        self.note(format!(
            "add_profile {} {} key={} context={:?}",
            profile.name,
            profile.model,
            profile.key.as_deref().unwrap_or("-"),
            profile
                .context_window
                .map(|window| (window.tokens, window.source)),
        ));
        Ok(ProfileRow {
            id: ProfileId::from_bytes([1; 16]),
            name: profile.name.clone(),
            model: profile.model.clone(),
        })
    }

    async fn register_project(&mut self, name: &str, path: &str) -> Result<ProjectRow, Error> {
        self.note(format!("register_project {name} {path}"));
        if self.fail_project > 0 {
            self.fail_project -= 1;
            return Err(cli_err!(Rejected, "the repository is already registered"));
        }
        Ok(project_row(path))
    }

    async fn create_session(&mut self, session: &NewSession) -> Result<SessionLite, Error> {
        self.note(format!(
            "create_session {:?} {} profile={}",
            session.title,
            session.mode.wire_name(),
            session.profile.is_some()
        ));
        if self.fail_session > 0 {
            self.fail_session -= 1;
            return Err(cli_err!(Unreachable, "the master could not be reached"));
        }
        Ok(SessionLite {
            title: session.title.clone().unwrap_or_default(),
            ..session_row()
        })
    }

    async fn create_invite(&mut self, label: &str, ttl_s: u32) -> Result<Zeroizing<String>, Error> {
        self.note(format!("create_invite {label} {ttl_s}"));
        Ok(Zeroizing::new("hn-code://pair?link".to_owned()))
    }

    async fn policy_facts(&mut self, _session: &SessionLite) -> Result<PolicyFacts, Error> {
        Ok(PolicyFacts {
            mode: client_state::view::Mode::Ask,
            profile: None,
        })
    }

    async fn set_policy(&mut self, change: PolicyChange) -> Result<(), Error> {
        self.note(format!(
            "set_policy mode={:?} profile={} timeout={:?}",
            change.mode,
            change.profile.is_some(),
            change.timeout
        ));
        Ok(())
    }

    async fn probe(&mut self) -> Result<(), Error> {
        self.note("probe".to_owned());
        if self.down > 0 {
            self.down -= 1;
            return Err(cli_err!(Unreachable, "the hn-code server did not answer"));
        }
        Ok(())
    }

    async fn shutdown(&mut self) {}
}

/// Scripted terminal input; running dry is an error, so a test never hangs.
pub(super) struct Script(VecDeque<Input>);

impl Source for Script {
    async fn next(&mut self) -> Result<Input, Error> {
        self.0
            .pop_front()
            .ok_or_else(|| cli_err!(Terminal, "the script ended"))
    }
}

/// `<enter>`, `<esc>`, `<down>`, `<up>` and `<ctrl-c>` are keys; anything else is typed.
pub(super) fn script(parts: &[&str]) -> Script {
    let mut inputs = VecDeque::new();
    for part in parts {
        match *part {
            "<enter>" => inputs.push_back(Input::Key(Key::Enter)),
            "<esc>" => inputs.push_back(Input::Key(Key::Esc)),
            "<down>" => inputs.push_back(Input::Key(Key::Down)),
            "<up>" => inputs.push_back(Input::Key(Key::Up)),
            "<backspace>" => inputs.push_back(Input::Key(Key::Backspace)),
            "<ctrl-c>" => inputs.push_back(Input::Key(Key::Ctrl('c'))),
            text => inputs.extend(text.chars().map(|c| Input::Key(Key::Char(c)))),
        }
    }
    Script(inputs)
}

/// Paints into memory; the last frame is what the user would see.
#[derive(Default)]
pub(super) struct Screen {
    pub(super) frames: Vec<String>,
}

impl Backend for Screen {
    fn size(&self) -> Result<TermSize, tui_wizard::Error> {
        Ok(TermSize::new(100, 30))
    }

    fn write_frame(&mut self, bytes: &[u8]) -> Result<(), tui_wizard::Error> {
        self.frames
            .push(String::from_utf8_lossy(bytes).into_owned());
        Ok(())
    }
}

/// A wizard, its host and the fake master's log.
pub(super) struct Rig {
    pub(super) wizard: Wizard,
    pub(super) host: SetupHost<FakeOps>,
    pub(super) log: Log,
}

pub(super) fn rig(kind: Kind, masters: Vec<MasterChoice>, ops: FakeOps, log: Log) -> Rig {
    let shared = Arc::new(Shared::default());
    let inputs = Inputs {
        kind,
        masters: masters.clone(),
        wanted: None,
        device_default: "host".to_owned(),
        shared: Arc::clone(&shared),
        repo: None,
    };
    Rig {
        wizard: build(&inputs),
        host: SetupHost::new(ops, kind, masters, shared, "host".to_owned()),
        log,
    }
}

impl Rig {
    /// Runs the script; the result is the outcome or the "script ended" error.
    pub(super) async fn run(
        &mut self,
        mut input: Script,
    ) -> (Result<tui_wizard::Outcome, Error>, Screen) {
        let mut terminal = Terminal::new(Screen::default());
        let result = drive(&mut self.wizard, &mut self.host, &mut input, &mut terminal).await;
        let screen = terminal.backend().frames.clone();
        if result.is_err() {
            eprintln!(
                "last screen: {}",
                screen
                    .iter()
                    .map(|frame| plain(frame).chars().take(110).collect::<String>())
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        }
        (result, Screen { frames: screen })
    }

    pub(super) fn log(&self) -> Vec<String> {
        self.log
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

pub(super) fn local_master(down: bool) -> MasterChoice {
    MasterChoice {
        key: MasterId::from_bytes([9; 32]).to_string(),
        label: "This computer".to_owned(),
        local: true,
        local_down: down,
    }
}

/// A temporary directory that is a git repository.
pub(super) fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".git")).unwrap();
    dir
}

/// A painted frame without escape sequences.
pub(super) fn plain(frame: &str) -> String {
    let mut out = String::new();
    let mut chars = frame.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for next in chars.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[test]
fn a_remote_master_accepts_a_path_under_its_home() {
    use super::flow::project::check_path;
    assert_eq!(check_path("~/app", false).unwrap(), "~/app");
    check_path("app", false).unwrap_err();
}
