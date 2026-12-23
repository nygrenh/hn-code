//! Setup, new session, defaults and the folder dialog, each in its states.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProfileId, ProjectId};
use client_state::view::{
    IntentFailure, IntentId, LocalModelListStatus, LocalModelView, Mode, Permission, ProviderKind,
    Q, SessionDefaults,
};
use iced::Element;

use crate::app::Message;
use crate::connection::SecretText;
use crate::defaults::{Defaults, Props as DefaultsProps};
use crate::folder_pick::{Entry, FolderPicker, FolderTarget, Listing, Picked, Repo, Shown};
use crate::launch::{Launch, Model, Project, Spec};
use crate::new_session::{NewSession, ProjectRow, Props as NewSessionProps, Where};
use crate::setup::{Detect, FoundState, KeyCheck, Props, Setup, Source, Stage};
use crate::ui::{Ctx, Spacing};

use super::group;

fn master() -> MasterId {
    MasterId::from_bytes([7; 32])
}

fn folder() -> Picked {
    Picked {
        path: "/home/me/Code/web".into(),
        name: "web".into(),
        head: Some("main".into()),
    }
}

fn listed(models: &[(&str, Option<u32>)]) -> Detect {
    Detect::Found {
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
    }
}

fn setup(detect: Detect) -> Setup {
    Setup {
        master: Some(master()),
        detect,
        folder: Some(folder()),
        ..Setup::default()
    }
}

fn working(mut setup: Setup, failure: Option<IntentFailure>) -> Setup {
    let spec = Spec {
        profile: None,
        project: Project::Folder {
            name: "web".into(),
            path: "/home/me/Code/web".into(),
        },
        model: Model::Saved,
    };
    let mut launch = Launch::new(master(), spec);
    match failure {
        Some(failure) => launch.failure = Some(failure),
        None => launch.asked = Some(IntentId::new(1)),
    }
    setup.launch = Some(launch);
    setup
}

/// The state the examples borrow.
pub(super) struct Flows {
    environments: Vec<crate::environment::EnvironmentPage>,
    setups: Vec<(Setup, Stage<'static>)>,
    new_session: NewSession,
    picker: FolderPicker,
}

impl Flows {
    pub(super) fn new() -> Self {
        let key = |text: &str| SecretText::new(text.into());
        let refused = Detect::Found {
            url: "http://127.0.0.1:30000/v1".into(),
            state: FoundState::NeedsKey(KeyCheck::Refused(
                LocalModelListStatus::AuthenticationFailed,
            )),
        };
        let service = Setup {
            source: Source::Service(ProviderKind::OpenRouter),
            key: key("sk-or-v1-example"),
            model: "anthropic/claude-sonnet".into(),
            ..setup(Detect::NotFound)
        };
        let ready = Stage::Ready { block: None };
        let setups = vec![
            (
                Setup::default(),
                Stage::Waiting(Some("This computer"), false),
            ),
            (setup(Detect::Idle), ready_stage(None)),
            (
                setup(listed(&[("qwen2.5-coder", Some(32768))])),
                ready_stage(None),
            ),
            (
                setup(refused),
                ready_stage(Some(client_present::StartBlock::NoKey)),
            ),
            (service, ready),
            (
                working(setup(listed(&[("qwen2.5-coder", None)])), None),
                ready_stage(Some(client_present::StartBlock::Working)),
            ),
            (
                working(
                    setup(listed(&[("qwen2.5-coder", None)])),
                    Some(IntentFailure::Timeout),
                ),
                ready_stage(None),
            ),
        ];
        let mut picker = FolderPicker::new(FolderTarget::NewSession, true, "~/Code".into());
        let repo = |head: &str| {
            Some(Repo {
                head: Some(head.into()),
            })
        };
        picker.shown = Shown::Listed(Listing {
            path: "~/Code".into(),
            repo: None,
            top: None,
            entries: vec![
                Entry {
                    name: "web".into(),
                    path: "/home/me/Code/web".into(),
                    repo: repo("main"),
                },
                Entry {
                    name: "notes".into(),
                    path: "/home/me/Code/notes".into(),
                    repo: None,
                },
            ],
        });
        picker.selected = Some("/home/me/Code/web".into());
        let project = Q::new(master(), ProjectId::from_bytes([1; 16]));
        let new_session = NewSession {
            master: master(),
            place: Where::Project(project),
            folder: Some(folder()),
            model: Model::Saved,
            advanced: true,
            launch: None,
        };
        // Fixed sample times are always in range.
        let environments = crate::demo::environment::pages(project).unwrap_or_default();
        Self {
            environments,
            setups,
            new_session,
            picker,
        }
    }

    pub(super) fn view<'a>(&'a self, ctx: Ctx) -> Element<'a, Message> {
        let defaults = SessionDefaults {
            mode: Mode::Agent,
            default_profile: Some(ProfileId::from_bytes([2; 16])),
            edit: Permission::Allow,
            run_commands: Permission::Allow,
        };
        let models = vec![
            (ProfileId::from_bytes([2; 16]), "Local qwen".to_owned()),
            (ProfileId::from_bytes([3; 16]), "OpenRouter".to_owned()),
        ];
        let project = ProjectRow {
            id: Q::new(master(), ProjectId::from_bytes([1; 16])),
            name: "study-calc".into(),
            path: "~/Code/test/study-calc".into(),
        };
        let screens = self.setups.iter().map(|(setup, stage)| {
            crate::setup::body(
                ctx,
                &Props {
                    setup,
                    stage: *stage,
                    here: true,
                    commands_unasked: true,
                },
            )
        });
        let setup = group(ctx, "Setup", screens);
        let new_session = group(
            ctx,
            "New session",
            [crate::new_session::body(
                ctx,
                &NewSessionProps {
                    screen: &self.new_session,
                    projects: vec![project],
                    defaults: Some(defaults),
                    models: models.clone(),
                },
            )],
        );
        let saved = group(
            ctx,
            "Session defaults",
            [crate::defaults::body(
                ctx,
                &DefaultsProps {
                    defaults: Some(defaults),
                    models,
                    saving: false,
                    failure: None,
                },
            )],
        );
        let environments = self.environments.iter().map(|page| {
            crate::environment::body(
                ctx,
                &crate::environment::Props {
                    page,
                    name: "web".into(),
                    clock: crate::connection::Clock::default(),
                    rules: Vec::new(),
                },
            )
        });
        let environments = group(ctx, "Command environment", environments);
        let folder = group(
            ctx,
            "Folder dialog",
            [crate::folder_pick::body(ctx, &self.picker)],
        );
        iced::widget::column![setup, new_session, saved, environments, folder]
            .spacing(ctx.space(Spacing::Xxl))
            .into()
    }
}

fn ready_stage(block: Option<client_present::StartBlock>) -> Stage<'static> {
    Stage::Ready { block }
}
