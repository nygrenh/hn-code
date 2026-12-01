//! Reading a master's state into [`Facts`].
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::view::{IncludeArchived, Intent, IntentReply, ReadRequest};

use super::super::facts::{Facts, ProfileRow, ProjectRow, SessionLite};
use crate::client::{Client, is_loopback};
use crate::commands::unexpected;

/// Most sessions read; the wizards only need to know whether any exist.
const SESSION_LIMIT: u16 = 200;

/// `2026-12-01T09:30:00Z` as `2026-12-01 09:30 UTC`.
pub(super) fn stamp(rfc3339: &str) -> String {
    let short: String = rfc3339.chars().take(16).collect();
    format!("{} UTC", short.replace('T', " "))
}

pub(super) async fn facts(client: &mut Client, master: MasterId) -> Result<Facts, Error> {
    let IntentReply::Profiles { profiles, .. } = client
        .request(Intent::Read(ReadRequest::ListProfiles(master)))
        .await?
    else {
        return Err(unexpected());
    };
    let IntentReply::Projects(projects) = client
        .request(Intent::Read(ReadRequest::ListProjects {
            master,
            include_archived: IncludeArchived::No,
        }))
        .await?
    else {
        return Err(unexpected());
    };
    let IntentReply::Sessions { rows, .. } = client
        .request(Intent::Read(ReadRequest::ListSessions {
            master,
            project: None,
            include_archived: IncludeArchived::No,
            after: None,
            limit: SESSION_LIMIT,
        }))
        .await?
    else {
        return Err(unexpected());
    };
    let IntentReply::Devices(devices) = client
        .request(Intent::Read(ReadRequest::ListDevices(master)))
        .await?
    else {
        return Err(unexpected());
    };
    let record = client
        .records()
        .iter()
        .find(|record| record.master_id() == master);
    Ok(Facts {
        master,
        label: client.label(master).unwrap_or_default(),
        local: record
            .and_then(|record| record.endpoints.first())
            .is_some_and(|endpoint| is_loopback(endpoint)),
        device_name: devices
            .iter()
            .find(|device| device.this_device)
            .map(|device| device.name.clone())
            .unwrap_or_default(),
        profiles: profiles
            .iter()
            .map(|row| ProfileRow {
                id: *row.id.id(),
                name: row.name.clone(),
                model: row.model.clone(),
            })
            .collect(),
        projects: projects
            .iter()
            .map(|row| ProjectRow {
                id: *row.id.id(),
                name: row.name.clone(),
                path: row.repo_path.clone(),
            })
            .collect(),
        sessions: rows
            .iter()
            .map(|row| SessionLite {
                id: *row.id.id(),
                project: row.project,
                title: row.title.clone(),
                created: stamp(&row.created_at.to_string()),
            })
            .collect(),
    })
}
