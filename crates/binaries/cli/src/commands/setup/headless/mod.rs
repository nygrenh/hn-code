//! `hn-code setup --non-interactive`: the wizard's work from flags, safe to rerun.
use crate::prelude::*;

use client_state::view::{Mode, ReasoningChoice};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::facts::{Facts, NewProfile, NewSession};
use super::flow::MasterChoice;
use super::flow::project::{check_path, name_from_path};
use super::ops::Ops;
use crate::args::{ModeArg, ProviderArg, ReasoningArg};
use crate::config::default_device_name;

/// The flags of a scripted run, with secrets already read.
#[derive(Default)]
pub(super) struct Request {
    pub(super) wanted_master: Option<String>,
    pub(super) local_master: bool,
    pub(super) link: Option<Zeroizing<String>>,
    pub(super) device_name: Option<String>,
    pub(super) provider: Option<ProviderArg>,
    pub(super) model: Option<String>,
    pub(super) base_url: Option<String>,
    pub(super) profile_name: Option<String>,
    pub(super) key: Option<Zeroizing<String>>,
    pub(super) no_key: bool,
    pub(super) reasoning: Option<ReasoningArg>,
    pub(super) fallbacks: Vec<String>,
    pub(super) project_path: Option<String>,
    pub(super) project_name: Option<String>,
    pub(super) branch: Option<String>,
    pub(super) session_title: Option<String>,
    pub(super) mode: Option<ModeArg>,
}

/// One thing the run found or made.
#[derive(Debug)]
pub(super) struct Item {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) created: bool,
}

/// What a run did.
#[derive(Debug, Default)]
pub(super) struct Report {
    pub(super) master: Option<Item>,
    pub(super) device: Option<String>,
    pub(super) profile: Option<Item>,
    pub(super) project: Option<Item>,
    pub(super) session: Option<Item>,
}

impl Report {
    pub(super) fn json(&self) -> Value {
        let item = |item: &Option<Item>| {
            item.as_ref().map_or(
                Value::Null,
                |item| json!({ "id": item.id, "name": item.name, "created": item.created }),
            )
        };
        json!({
            "master": item(&self.master),
            "device": self.device,
            "profile": item(&self.profile),
            "project": item(&self.project),
            "session": item(&self.session),
        })
    }

    pub(super) fn lines(&self) -> Vec<String> {
        let line = |what: &str, item: &Option<Item>| {
            item.as_ref().map(|item| {
                let verb = if item.created { "created" } else { "reused" };
                let name = if item.name.trim().is_empty() {
                    format!("untitled {what}")
                } else {
                    item.name.clone()
                };
                format!("{what} {name} ({verb})")
            })
        };
        [
            line("server", &self.master),
            self.device.as_ref().map(|name| format!("device {name}")),
            line("model", &self.profile),
            line("project", &self.project),
            line("session", &self.session),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

fn usage(message: &str) -> Error {
    cli_err!(Usage, message.to_owned())
}

/// Sets up everything `request` names that does not exist yet.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for flags that do not add up; connection and request failures.
/// Anything created before the failure stays; a rerun continues from there.
pub(super) async fn run_with<O: Ops>(
    ops: &mut O,
    request: Request,
    masters: &[MasterChoice],
) -> Result<Report, Error> {
    check_flags(&request)?;
    let mut report = Report::default();
    let key = master(ops, &request, masters, &mut report).await?;
    let facts = ops.open(&key).await?;
    let created = report.master.as_ref().is_some_and(|item| item.created);
    report.master = Some(Item {
        id: facts.master.to_string(),
        name: facts.label.clone(),
        created,
    });
    if let Some(name) = request.device_name.as_deref()
        && name != facts.device_name
    {
        ops.rename_device(name).await?;
    }
    report.device = Some(
        request
            .device_name
            .clone()
            .unwrap_or(facts.device_name.clone()),
    );
    let profile = profile(ops, &request, &facts, &mut report).await?;
    let project = project(ops, &request, &facts, &mut report).await?;
    session(ops, &request, &facts, (profile, project), &mut report).await?;
    Ok(report)
}

/// Flags that cannot work together, found before anything is changed.
fn check_flags(request: &Request) -> Result<(), Error> {
    if request.model.is_none() {
        return Ok(());
    }
    let openrouter = request.provider.unwrap_or(ProviderArg::OpenRouter) == ProviderArg::OpenRouter;
    if !openrouter && !request.fallbacks.is_empty() {
        return Err(usage("--fallback applies only to an OpenRouter model"));
    }
    if openrouter && request.base_url.is_some() {
        return Err(usage("--base-url applies only to --provider openai"));
    }
    let own_server = !openrouter && request.base_url.is_some();
    if request.key.is_none() && !request.no_key && !own_server {
        return Err(usage(
            "this model needs an API key: pass --api-key-stdin, or --no-api-key to go without",
        ));
    }
    Ok(())
}

async fn master<O: Ops>(
    ops: &mut O,
    request: &Request,
    masters: &[MasterChoice],
    report: &mut Report,
) -> Result<String, Error> {
    let known = match request.wanted_master.as_deref() {
        Some(wanted) => masters
            .iter()
            .find(|master| master.label == wanted || master.key.starts_with(wanted)),
        None if request.link.is_none() && masters.len() > 1 => {
            return Err(usage(
                "several servers are registered; choose one with --master",
            ));
        }
        None if request.link.is_none() => masters.first(),
        None => None,
    };
    let device = request
        .device_name
        .clone()
        .unwrap_or_else(default_device_name);
    let (link, started) = match (known, &request.link) {
        (_, Some(link)) => (Some(link.clone()), false),
        (None, None) if request.local_master => (ops.start_local(true).await?, true),
        (Some(master), None) if request.local_master && master.local_down => {
            ops.start_local(false).await?;
            (None, true)
        }
        (None, None) => {
            return Err(usage(
                "no hn-code server is set up; pass --local-master, or --master-link-stdin with a connection link",
            ));
        }
        (Some(_), None) => (None, false),
    };
    let _ = started;
    match (known, link) {
        (Some(master), None) => Ok(master.key.clone()),
        (_, Some(link)) => {
            let key = ops.pair(&link, &device).await?;
            report.master = Some(Item {
                id: key.clone(),
                name: String::new(),
                created: known.is_none(),
            });
            Ok(key)
        }
        (None, None) => Err(usage("no hn-code server is chosen")),
    }
}

async fn profile<O: Ops>(
    ops: &mut O,
    request: &Request,
    facts: &Facts,
    report: &mut Report,
) -> Result<Option<crate::commands::setup::facts::ProfileRow>, Error> {
    let Some(model) = request.model.as_deref() else {
        let named = request
            .profile_name
            .as_deref()
            .and_then(|name| facts.profiles.iter().find(|row| row.name == name));
        let only = match facts.profiles.as_slice() {
            [only] => Some(only),
            _ => None,
        };
        let found = named.or(only).cloned();
        report.profile = found.as_ref().map(|row| Item {
            id: row.id.to_string(),
            name: row.name.clone(),
            created: false,
        });
        return Ok(found);
    };
    let name = request
        .profile_name
        .clone()
        .unwrap_or_else(|| model.rsplit('/').next().unwrap_or(model).to_owned());
    if let Some(existing) = facts.profiles.iter().find(|row| row.name == name) {
        report.profile = Some(Item {
            id: existing.id.to_string(),
            name,
            created: false,
        });
        return Ok(Some(existing.clone()));
    }
    let openrouter = request.provider.unwrap_or(ProviderArg::OpenRouter) == ProviderArg::OpenRouter;
    let profile = NewProfile {
        name: name.clone(),
        openrouter,
        base_url: request.base_url.clone(),
        model: model.to_owned(),
        reasoning: reasoning(request.reasoning),
        fallbacks: request.fallbacks.clone(),
        deny_data_collection: false,
        key: request.key.as_ref().map(|key| key.trim().to_owned()),
    };
    let row = ops.add_profile(&profile).await?;
    report.profile = Some(Item {
        id: row.id.to_string(),
        name,
        created: true,
    });
    Ok(Some(row))
}

fn reasoning(arg: Option<ReasoningArg>) -> ReasoningChoice {
    match arg {
        None | Some(ReasoningArg::Default) => ReasoningChoice::Default,
        Some(ReasoningArg::Off) => ReasoningChoice::Off,
        Some(other) => other
            .level()
            .map_or(ReasoningChoice::Default, ReasoningChoice::Effort),
    }
}

async fn project<O: Ops>(
    ops: &mut O,
    request: &Request,
    facts: &Facts,
    report: &mut Report,
) -> Result<Option<crate::commands::setup::facts::ProjectRow>, Error> {
    let Some(raw) = request.project_path.as_deref() else {
        let only = match facts.projects.as_slice() {
            [only] => Some(only.clone()),
            _ => None,
        };
        report.project = only.as_ref().map(|row| Item {
            id: row.id.to_string(),
            name: row.name.clone(),
            created: false,
        });
        return Ok(only);
    };
    let path = check_path(raw.trim(), facts.local).map_err(|message| cli_err!(Usage, message))?;
    if let Some(existing) = facts.projects.iter().find(|row| row.path == path) {
        report.project = Some(Item {
            id: existing.id.to_string(),
            name: existing.name.clone(),
            created: false,
        });
        return Ok(Some(existing.clone()));
    }
    let name = request
        .project_name
        .clone()
        .unwrap_or_else(|| name_from_path(&path));
    let row = ops
        .register_project(&name, &path, request.branch.as_deref())
        .await?;
    report.project = Some(Item {
        id: row.id.to_string(),
        name,
        created: true,
    });
    Ok(Some(row))
}

async fn session<O: Ops>(
    ops: &mut O,
    request: &Request,
    facts: &Facts,
    (profile, project): (
        Option<crate::commands::setup::facts::ProfileRow>,
        Option<crate::commands::setup::facts::ProjectRow>,
    ),
    report: &mut Report,
) -> Result<(), Error> {
    let Some(project) = project else {
        return Ok(());
    };
    let title = request
        .session_title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let existing = match title {
        Some(title) => facts
            .sessions
            .iter()
            .find(|row| row.project == project.id && row.title == title),
        None => facts.sessions.first(),
    };
    if let Some(existing) = existing {
        report.session = Some(Item {
            id: existing.id.to_string(),
            name: existing.title.clone(),
            created: false,
        });
        return Ok(());
    }
    let mode = request.mode.map_or(Mode::Agent, Mode::from);
    let created = ops
        .create_session(&NewSession {
            project: project.id,
            title: title.map(str::to_owned),
            mode,
            profile: profile.map(|row| row.id),
        })
        .await?;
    report.session = Some(Item {
        id: created.id.to_string(),
        name: created.title,
        created: true,
    });
    Ok(())
}
