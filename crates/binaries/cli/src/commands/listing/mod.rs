//! `hn-code sessions ls`: one master's sessions, or every master's grouped by
//! master and project. An unreachable master lists its offline cache.
use crate::prelude::*;

use client_present::Case;
use client_runtime::re_exports::MasterId;
use client_state::re_exports::ProjectId;
use client_state::view::{
    IncludeArchived, Intent, IntentReply, ProjectView, ReadRequest, SessionRow, ViewSource,
};
use serde_json::{Value, json};

use super::catalog::archived;
use super::unexpected;
use crate::args::SessionsLs;
use crate::client::{Client, Offline, Reach};
use crate::config::Settings;
use crate::output;

/// One master's part of the listing.
#[derive(Debug)]
pub(crate) struct Listing {
    pub(crate) master: MasterId,
    pub(crate) label: String,
    pub(crate) rows: Result<Rows, Error>,
}

/// Session rows and where they came from.
#[derive(Debug, Default)]
pub(crate) struct Rows {
    pub(crate) source: ViewSource,
    pub(crate) projects: Vec<ProjectView>,
    pub(crate) sessions: Vec<SessionRow>,
    pub(crate) more: bool,
}

/// Lists sessions. Without `--master` and with several masters registered,
/// every master is listed and one that fails is reported in its group.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for an unknown `--master`; with one master its
/// connection and request failures; with several, the first failure when
/// every master failed.
pub(crate) async fn list_sessions(
    settings: &Settings,
    wanted: Option<&str>,
    args: SessionsLs,
    json: bool,
) -> Result<Exit, Error> {
    let mut client = Client::start(settings).await?;
    let result = collect(&mut client, wanted, &args).await;
    client.shutdown().await;
    let mut listings = result?;
    if listings.len() == 1 {
        let listing = listings.remove(0);
        return print_one(&listing.label, listing.rows?, json);
    }
    if listings.iter().all(|listing| listing.rows.is_err()) {
        return match listings.into_iter().find_map(|listing| listing.rows.err()) {
            Some(error) => Err(error),
            None => Ok(Exit::Success),
        };
    }
    if json {
        let masters: Vec<_> = listings.iter().map(listing_json).collect();
        output::json_line(&json!({ "masters": masters }))?;
    } else {
        for listing in &listings {
            for line in listing_text(listing) {
                output::line(&line)?;
            }
        }
    }
    Ok(Exit::Success)
}

async fn collect(
    client: &mut Client,
    wanted: Option<&str>,
    args: &SessionsLs,
) -> Result<Vec<Listing>, Error> {
    let masters: Vec<MasterId> = if wanted.is_none() && client.records().len() > 1 {
        client
            .records()
            .iter()
            .map(client_runtime::re_exports::RegistryRecord::master_id)
            .collect()
    } else {
        vec![client.select_master(wanted)?]
    };
    let grouped = masters.len() > 1;
    let mut listings = Vec::with_capacity(masters.len());
    for master in masters {
        let rows = rows(client, master, args, grouped).await;
        listings.push(Listing {
            master,
            label: client.label(master).unwrap_or_default(),
            rows,
        });
    }
    Ok(listings)
}

async fn rows(
    client: &mut Client,
    master: MasterId,
    args: &SessionsLs,
    grouped: bool,
) -> Result<Rows, Error> {
    match client.ready_or_cached(master, Offline::UseCache).await? {
        Reach::Online => {
            let read = ReadRequest::ListSessions {
                master,
                project: args.project,
                include_archived: archived(args.archived),
                after: None,
                limit: args.limit,
            };
            let IntentReply::Sessions { rows, next } = client.request(Intent::Read(read)).await?
            else {
                return Err(unexpected());
            };
            let projects = if grouped {
                let read = ReadRequest::ListProjects {
                    master,
                    include_archived: IncludeArchived::Yes,
                };
                match client.request(Intent::Read(read)).await? {
                    IntentReply::Projects(projects) => projects,
                    IntentReply::Done
                    | IntentReply::Project(..)
                    | IntentReply::Session(..)
                    | IntentReply::Profile(..)
                    | IntentReply::Enqueued(..)
                    | IntentReply::StopAccepted(..)
                    | IntentReply::Sessions { .. }
                    | IntentReply::SessionDetail(..)
                    | IntentReply::Profiles { .. }
                    | IntentReply::SessionDefaults(..)
                    | IntentReply::ModelServer(..)
                    | IntentReply::ProjectEnvironment(..)
                    | IntentReply::EnvironmentSource(..)
                    | IntentReply::MasterInfo(..)
                    | IntentReply::Models(..)
                    | IntentReply::LocalModels(..)
                    | IntentReply::ProbedLocalModels(..)
                    | IntentReply::BlobChunk(..)
                    | IntentReply::ScratchPage(..)
                    | IntentReply::ScratchChunk(..)
                    | IntentReply::Children(..)
                    | IntentReply::Scripts(..)
                    | IntentReply::ToolArgs(..)
                    | IntentReply::ApprovalResponded(..)
                    | IntentReply::PlanResponded(..)
                    | IntentReply::ChoiceResponded(..)
                    | IntentReply::SummaryChoice(_)
                    | IntentReply::QueueItemEdited(..)
                    | IntentReply::SessionDeleted(..)
                    | IntentReply::Queue { .. }
                    | IntentReply::Approvals { .. }
                    | IntentReply::Devices(..)
                    | IntentReply::Device(..)
                    | IntentReply::Invites(..)
                    | IntentReply::InviteCreated(..)
                    | IntentReply::InviteRevoked(..)
                    | IntentReply::WorkItem(..) => return Err(unexpected()),
                }
            } else {
                Vec::new()
            };
            Ok(Rows {
                source: ViewSource::Master,
                projects,
                sessions: rows,
                more: next.is_some(),
            })
        }
        Reach::Cached => {
            let snapshot = client.handle().snapshot();
            let list = snapshot
                .master(master)
                .map(|view| view.session_list().as_ref().clone())
                .unwrap_or_default();
            Ok(cached(list.projects, &list.sessions, args))
        }
    }
}

/// The cached rows `args` asks for, newest activity first.
pub(crate) fn cached(projects: Vec<ProjectView>, rows: &[SessionRow], args: &SessionsLs) -> Rows {
    let mut matching = rows
        .iter()
        .filter(|row| args.project.is_none_or(|project| row.project == project))
        .filter(|row| args.archived || !row.archived);
    let sessions: Vec<SessionRow> = matching
        .by_ref()
        .take(usize::from(args.limit))
        .cloned()
        .collect();
    Rows {
        source: ViewSource::Cache,
        projects,
        sessions,
        more: matching.next().is_some(),
    }
}

/// `master` or `cache`.
pub(crate) const fn source_name(source: ViewSource) -> &'static str {
    match source {
        ViewSource::Master => "master",
        ViewSource::Cache => "cache",
    }
}

fn print_one(label: &str, rows: Rows, json: bool) -> Result<Exit, Error> {
    if json {
        let sessions: Vec<_> = rows.sessions.iter().map(output::session).collect();
        output::json_line(&json!({
            "sessions": sessions,
            "more": rows.more,
            "source": source_name(rows.source),
        }))?;
    } else {
        if rows.source == ViewSource::Cache {
            eprintln!("hn-code: {label} is offline; showing cached sessions");
        }
        let lines: Vec<_> = rows
            .sessions
            .iter()
            .map(|row| session_line(&rows.sessions, row))
            .collect();
        output::lines_or_note(
            &lines,
            "No sessions yet. Create one with `hn-code sessions new` or `hn-code setup`.",
        )?;
    }
    Ok(Exit::Success)
}

/// A session's text row, marked when another session is at work in its folder.
fn session_line(rows: &[SessionRow], row: &SessionRow) -> String {
    let line = output::session_text(row);
    if rows.iter().any(|other| other.works_beside(row)) {
        let note = client_present::folder_shared().headline(Case::Lower);
        format!("{line}  ({note})")
    } else {
        line
    }
}

/// Sessions grouped by project, projects by name; unknown projects by id.
fn by_project(rows: &Rows) -> Vec<(ProjectId, String, Vec<&SessionRow>)> {
    let mut groups: Vec<(ProjectId, String, Vec<&SessionRow>)> = Vec::new();
    for row in &rows.sessions {
        match groups.iter_mut().find(|(id, _, _)| *id == row.project) {
            Some((_, _, sessions)) => sessions.push(row),
            None => {
                let name = rows
                    .projects
                    .iter()
                    .find(|project| *project.id.id() == row.project)
                    .map_or_else(|| row.project.to_string(), |project| project.name.clone());
                groups.push((row.project, name, vec![row]));
            }
        }
    }
    groups.sort_by(|left, right| left.1.cmp(&right.1));
    groups
}

/// One master's group as JSON; a failed master carries `error` instead of rows.
pub(crate) fn listing_json(listing: &Listing) -> Value {
    let id = listing.master.to_string();
    match &listing.rows {
        Ok(rows) => {
            let projects: Vec<Value> = by_project(rows)
                .into_iter()
                .map(|(project, name, sessions)| {
                    let sessions: Vec<_> = sessions.into_iter().map(output::session).collect();
                    json!({ "id": project.to_string(), "name": name, "sessions": sessions })
                })
                .collect();
            json!({
                "id": id,
                "label": listing.label,
                "source": source_name(rows.source),
                "more": rows.more,
                "projects": projects,
            })
        }
        Err(error) => json!({
            "id": id,
            "label": listing.label,
            "source": null,
            "error": { "kind": crate::error::kind_name(&error.kind()), "message": error.message() },
        }),
    }
}

/// One master's group as indented text lines.
pub(crate) fn listing_text(listing: &Listing) -> Vec<String> {
    let mut header = listing.label.clone();
    let rows = match &listing.rows {
        Ok(rows) => rows,
        Err(error) => {
            header.push_str(&format!("  unavailable: {}", error.message()));
            return vec![header];
        }
    };
    if rows.source == ViewSource::Cache {
        header.push_str("  offline, cached");
    }
    let mut lines = vec![header];
    for (_, name, sessions) in by_project(rows) {
        lines.push(format!("  {name}"));
        lines.extend(
            sessions
                .into_iter()
                .map(|row| format!("    {}", session_line(&rows.sessions, row))),
        );
    }
    if rows.more {
        lines.push(String::from("  …more"));
    }
    lines
}
