//! Captured command environments of projects (0x0221..0x0229).
use crate::prelude::*;

use id_base::ProjectId;
use master_runtime::EnvironmentView;
use protocol::{ClientBody, Kind, ServerBody, WireError};

use super::failed;
use crate::{
    conn::Conn,
    wire::{inbound, outbound},
};

/// Answers one environment request; `None` for any other body.
pub(super) async fn answer(
    conn: &Conn,
    body: &ClientBody,
) -> Option<Result<ServerBody, WireError>> {
    let runtime = &conn.shared.runtime;
    let result = match body {
        ClientBody::GetProjectEnvironment(body) => {
            let view = runtime.project_environment(body.project_id).await;
            view_of(conn, body.project_id, Kind::GET_PROJECT_ENVIRONMENT, view)
        }
        ClientBody::ConfigureEnvironment(body) => {
            let command = match inbound::configure_environment(body) {
                Ok(command) => command,
                Err(error) => return Some(Err(error)),
            };
            let view = runtime.configure_environment(command).await;
            view_of(conn, body.project_id, Kind::CONFIGURE_ENVIRONMENT, view)
        }
        ClientBody::InspectEnvironment(body) => runtime
            .inspect_environment(body.project_id)
            .await
            .map(|report| {
                ServerBody::EnvironmentSource(outbound::environment_source(
                    body.project_id,
                    &report,
                ))
            })
            .map_err(failed(conn, Kind::INSPECT_ENVIRONMENT)),
        ClientBody::CaptureEnvironment(body) => {
            let command = inbound::capture_environment(body);
            let view = runtime
                .capture_environment(command, conn.catalog_actor())
                .await;
            view_of(conn, body.project_id, Kind::CAPTURE_ENVIRONMENT, view)
        }
        ClientBody::CancelEnvironmentCapture(body) => {
            let view = runtime.cancel_environment_capture(body.project_id).await;
            let kind = Kind::CANCEL_ENVIRONMENT_CAPTURE;
            view_of(conn, body.project_id, kind, view)
        }
        ClientBody::ActivateEnvironment(body) => {
            let command = inbound::activate_environment(body);
            let view = runtime
                .activate_environment(command, conn.catalog_actor())
                .await;
            view_of(conn, body.project_id, Kind::ACTIVATE_ENVIRONMENT, view)
        }
        ClientBody::ClearEnvironment(body) => {
            let revision = match inbound::revision(body.expected_revision) {
                Ok(revision) => revision,
                Err(error) => return Some(Err(error)),
            };
            let view = runtime.clear_environment(body.project_id, revision).await;
            view_of(conn, body.project_id, Kind::CLEAR_ENVIRONMENT, view)
        }
        _ => return None,
    };
    Some(result)
}

fn view_of(
    conn: &Conn,
    project_id: ProjectId,
    kind: Kind,
    view: Result<EnvironmentView, master_runtime::Error>,
) -> Result<ServerBody, WireError> {
    let view = view.map_err(failed(conn, kind))?;
    let info = outbound::project_environment(project_id, &view);
    Ok(ServerBody::ProjectEnvironmentInfo(info))
}
