//! The step lists of every setup wizard and the rules that skip steps.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};

use client_state::view::{LocalModelView, ModelView};

use tui_wizard::{
    Answer, Confirm, Done, Progress, Review, SecretInput, Select, SelectItem, Step, TextInput,
    Wizard,
};

use crate::commands::setup::facts::Facts;
use crate::invite;

pub(super) use sync::{ApplyPhase, ConnectPhase, Context, adjusts, plan};

pub(super) mod model;
pub(super) mod policy;
pub(super) mod project;
mod sync;

/// Which wizard runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::commands::setup) enum Kind {
    FirstRun,
    Profile,
    Project,
    Session,
    Invite,
    Policy,
}

/// Whether a group of steps runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Need {
    Always,
    /// Only when the master holds none yet.
    IfMissing,
    Never,
}

impl Need {
    /// `missing` is `None` before the master has been read.
    pub(super) fn active(self, missing: Option<bool>) -> bool {
        match self {
            Self::Always => true,
            Self::IfMissing => missing.unwrap_or(true),
            Self::Never => false,
        }
    }
}

/// The step groups of a wizard kind.
#[derive(Clone, Copy, Debug)]
pub(super) struct Groups {
    pub(super) device: bool,
    pub(super) model: Need,
    pub(super) project: Need,
    pub(super) session: Need,
}

impl Kind {
    pub(super) const fn groups(self) -> Groups {
        let none = Groups {
            device: false,
            model: Need::Never,
            project: Need::Never,
            session: Need::Never,
        };
        match self {
            Self::FirstRun => Groups {
                device: true,
                model: Need::IfMissing,
                project: Need::IfMissing,
                session: Need::IfMissing,
            },
            Self::Profile => Groups {
                model: Need::Always,
                ..none
            },
            Self::Project => Groups {
                model: Need::IfMissing,
                project: Need::Always,
                session: Need::Always,
                ..none
            },
            Self::Session => Groups {
                model: Need::IfMissing,
                project: Need::IfMissing,
                session: Need::Always,
                ..none
            },
            Self::Invite | Self::Policy => none,
        }
    }

    const fn title(self) -> &'static str {
        match self {
            Self::FirstRun => "Set up hn-code",
            Self::Profile => "Add a model",
            Self::Project => "Add a project",
            Self::Session => "Start a session",
            Self::Invite => "Connect another device",
            Self::Policy => "Change session settings",
        }
    }
}

/// A registered master the user can pick.
#[derive(Clone, Debug)]
pub(in crate::commands::setup) struct MasterChoice {
    /// The master's id.
    pub(in crate::commands::setup) key: String,
    pub(in crate::commands::setup) label: String,
    /// It runs on this computer.
    pub(in crate::commands::setup) local: bool,
    /// It runs on this computer and is not running now.
    pub(in crate::commands::setup) local_down: bool,
}

/// Facts the step validators read; set once the master is connected.
#[derive(Debug, Default)]
pub(in crate::commands::setup) struct Shared {
    pub(in crate::commands::setup) local: AtomicBool,
    pub(in crate::commands::setup) profile_names: Mutex<Vec<String>>,
    /// What the connected master holds.
    pub(in crate::commands::setup) facts: Mutex<Option<Facts>>,
    /// The catalogue read so far.
    pub(in crate::commands::setup) models: Mutex<Vec<ModelView>>,
    /// Models discovered from an unsaved local endpoint.
    pub(in crate::commands::setup) local_models: Mutex<Vec<LocalModelView>>,
}

/// What building a wizard needs.
pub(in crate::commands::setup) struct Inputs {
    pub(in crate::commands::setup) kind: Kind,
    pub(in crate::commands::setup) masters: Vec<MasterChoice>,
    /// The `--master` choice, if any.
    pub(in crate::commands::setup) wanted: Option<String>,
    pub(in crate::commands::setup) device_default: String,
    pub(in crate::commands::setup) shared: Arc<Shared>,
    /// The repository the process runs in, offered as the project folder.
    pub(in crate::commands::setup) repo: Option<String>,
}

/// Builds the wizard of `inputs.kind`.
pub(in crate::commands::setup) fn build(inputs: &Inputs) -> Wizard {
    let groups = inputs.kind.groups();
    let mut steps = head(inputs);
    if groups.device {
        steps.push(device(&inputs.device_default));
    }
    steps.extend(model::steps(&inputs.shared));
    steps.extend(project::steps(&inputs.shared));
    if inputs.kind == Kind::Invite {
        steps.extend(policy::invite_steps());
    }
    if inputs.kind == Kind::Policy {
        steps.extend(policy::policy_steps());
    }
    steps.extend(tail(inputs.kind));
    let shared = Arc::clone(&inputs.shared);
    let masters = inputs.masters.clone();
    let kind = inputs.kind;
    let repo = inputs.repo.clone();
    Wizard::with_rule(inputs.kind.title(), steps, move |answers| {
        let facts = shared.facts.lock().unwrap_or_else(PoisonError::into_inner);
        let models = shared.models.lock().unwrap_or_else(PoisonError::into_inner);
        let local_models = shared
            .local_models
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let context = Context {
            kind,
            masters: &masters,
            facts: facts.as_ref(),
            models: &models,
            local_models: &local_models,
            repo: repo.as_deref(),
        };
        adjusts(&context, answers)
    })
}

fn head(inputs: &Inputs) -> Vec<Step> {
    let first = inputs.kind == Kind::FirstRun;
    let mut items: Vec<SelectItem> = inputs
        .masters
        .iter()
        .map(|master| {
            let place = if master.local {
                "On this computer"
            } else {
                "On another computer"
            };
            let note = if master.local_down {
                "Not running right now"
            } else {
                ""
            };
            let text = if note.is_empty() {
                place.to_owned()
            } else {
                format!("{place}. {note}")
            };
            SelectItem::new(&master.key, &master.label).describe(&text)
        })
        .collect();
    if first && !inputs.masters.iter().any(|master| master.local) {
        items.push(
            SelectItem::new("new-local", "Run hn-code on this computer").describe(
                "Recommended. Starts a hn-code server here; your code stays on this computer.",
            ),
        );
    }
    if first {
        let label = if inputs.masters.is_empty() {
            "Connect to a hn-code server on another computer"
        } else {
            "Connect to a different hn-code server"
        };
        items.push(
            SelectItem::new("new-remote", label)
                .describe("You need a connection link from that server."),
        );
    }
    let default = inputs
        .wanted
        .as_deref()
        .and_then(|wanted| {
            inputs
                .masters
                .iter()
                .find(|master| master.label == wanted || master.key.starts_with(wanted))
        })
        .map_or_else(
            || {
                inputs
                    .masters
                    .first()
                    .map_or("new-local", |master| master.key.as_str())
            },
            |master| master.key.as_str(),
        )
        .to_owned();
    let mut select = Select::new();
    for item in items {
        select = select.item(item);
    }
    let select = if first {
        select
    } else {
        select.auto_skip_single()
    };
    let select = select.default_key(&default);
    vec![
        Step::select("master", "Which hn-code server do you want to use?", select)
            .help("hn-code works through a small server, called the master, on the computer that holds your code.")
            .review_as("hn-code server"),
        Step::secret(
            "link",
            "Paste the connection link",
            SecretInput::new().placeholder("hn-code://pair?..."),
        )
        .help("Create one on the server's computer with `hn-code-master invite`, or on a connected device with `hn-code invites create`.")
        .validate(|_, answer| match answer {
            Answer::Secret(link) if invite::from_uri(link.expose().trim()).is_ok() => Ok(()),
            _ => Err("That is not a hn-code connection link; it starts with hn-code://pair.".to_owned()),
        }),
        Step::confirm("start_local", "Start the hn-code server?", Confirm::new(true))
            .help("The hn-code server on this computer is not running. hn-code needs it to work.")
            .validate(|_, answer| match answer {
                Answer::Bool(false) => Err(
                    "hn-code needs its server. Choose Yes, or press Esc to go back.".to_owned(),
                ),
                _ => Ok(()),
            }),
        Step::progress("connect", "Connecting", Progress::new(&["Check the connection"])),
    ]
}

fn device(default: &str) -> Step {
    Step::text(
        "device",
        "Name this device",
        TextInput::new().initial(default),
    )
    .help("Your other devices and the server show this name.")
    .review_as("This device")
    .validate(|_, answer| match answer {
        Answer::Text(name) if name.trim().is_empty() => Err("Give this device a name.".to_owned()),
        Answer::Text(name) if name.trim().chars().count() > 64 => {
            Err("Use at most 64 characters.".to_owned())
        }
        _ => Ok(()),
    })
}

fn tail(kind: Kind) -> Vec<Step> {
    let confirm = match kind {
        Kind::FirstRun => "Set up",
        Kind::Profile => "Save the model",
        Kind::Project => "Add the project",
        Kind::Session => "Start the session",
        Kind::Invite => "Create the link",
        Kind::Policy => "Apply the changes",
    };
    vec![
        Step::review("review", "Check your choices", Review::new(confirm))
            .help("Pick a line to change it."),
        Step::progress("apply", "Working", Progress::new(&["Finish"])),
        Step::done("done", "Done", Done::new("Done")),
    ]
}
