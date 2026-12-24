//! Model profiles and provider model catalogues (0x03xx).
use crate::prelude::*;

use master_runtime::{LocalModelsStatus, ModelPageCursor};
use protocol::{
    AddProfile, Kind, ListLocalModels, ListModels, LocalModelListStatus, LocalModelW, LocalModels,
    MAX_MODEL_PAGE, ModelServerInfo, ProbeLocalModels, ProbedLocalModels, ProfileList,
    ProfileRemoved, ProfileUpdated, RemoveProfile, ServerBody, SetModelServer, SetProfileSecret,
    UpdateProfile, WireError,
};

use super::{failed, fits, limit};
use crate::{
    conn::Conn,
    wire::{inbound, outbound},
};

/// Most profiles one `ProfileList` carries.
const MAX_PROFILES: u16 = 128;

pub(super) async fn list(conn: &Conn) -> Result<ServerBody, WireError> {
    let runtime = &conn.shared.runtime;
    let failed = failed(conn, Kind::LIST_PROFILES);
    let profiles = runtime
        .list_profiles(limit(MAX_PROFILES)?)
        .await
        .map_err(&failed)?;
    Ok(ServerBody::ProfileList(ProfileList {
        profiles: profiles
            .iter()
            .map(|listing| outbound::profile_info(&listing.profile, listing.used_by_sessions))
            .collect(),
        title_profile: runtime.title_profile().await.map_err(&failed)?,
        servers: runtime
            .list_model_servers()
            .await
            .map_err(&failed)?
            .into_iter()
            .map(outbound::model_server)
            .collect(),
    }))
}

pub(super) async fn add(conn: &Conn, body: AddProfile) -> Result<ServerBody, WireError> {
    let key = body.idempotency_key;
    let command = inbound::add_profile(body)?;
    let outcome = conn
        .shared
        .runtime
        .add_profile(command, conn.catalog_actor(), key)
        .await
        .map_err(failed(conn, Kind::ADD_PROFILE))?;
    Ok(updated(&outcome.value, outcome.replayed))
}

pub(super) async fn update(conn: &Conn, body: &UpdateProfile) -> Result<ServerBody, WireError> {
    let command = inbound::update_profile(body)?;
    let outcome = conn
        .shared
        .runtime
        .update_profile(command, conn.catalog_actor(), body.idempotency_key)
        .await
        .map_err(failed(conn, Kind::UPDATE_PROFILE))?;
    Ok(updated(&outcome.value, outcome.replayed))
}

pub(super) async fn set_secret(
    conn: &Conn,
    body: &SetProfileSecret,
) -> Result<ServerBody, WireError> {
    let secret = inbound::provider_secret(&body.secret)?;
    let outcome = conn
        .shared
        .runtime
        .set_profile_secret(
            body.profile_id,
            secret,
            conn.catalog_actor(),
            body.idempotency_key,
        )
        .await
        .map_err(failed(conn, Kind::SET_PROFILE_SECRET))?;
    Ok(updated(&outcome.value, outcome.replayed))
}

pub(super) async fn set_server(conn: &Conn, body: SetModelServer) -> Result<ServerBody, WireError> {
    let command = inbound::set_model_server(body)?;
    let server = conn
        .shared
        .runtime
        .set_model_server(command)
        .await
        .map_err(failed(conn, Kind::SET_MODEL_SERVER))?;
    Ok(ServerBody::ModelServerInfo(ModelServerInfo {
        server: outbound::model_server(server),
    }))
}

pub(super) async fn remove(conn: &Conn, body: &RemoveProfile) -> Result<ServerBody, WireError> {
    let outcome = conn
        .shared
        .runtime
        .remove_profile(body.profile_id, conn.catalog_actor(), body.idempotency_key)
        .await
        .map_err(failed(conn, Kind::REMOVE_PROFILE))?;
    Ok(ServerBody::ProfileRemoved(ProfileRemoved {
        profile_id: body.profile_id,
        replayed: outbound::replayed(outcome.replayed),
    }))
}

/// Mutation replies leave `used_by_sessions` at zero; `ListProfiles` carries the count.
fn updated(profile: &catalog::ModelProfile, replayed: bool) -> ServerBody {
    ServerBody::ProfileUpdated(ProfileUpdated {
        profile: outbound::profile_info(profile, 0),
        replayed: outbound::replayed(replayed),
    })
}

/// One catalogue page, trimmed to the frame budget; the token then resumes after the
/// last model kept.
pub(super) async fn list_models(conn: &Conn, body: &ListModels) -> Result<ServerBody, WireError> {
    let request = inbound::list_models(body)?;
    let page = conn
        .shared
        .runtime
        .list_models(request.kind, request.query, request.after, request.limit)
        .await
        .map_err(failed(conn, Kind::LIST_MODELS))?;
    let mut reply = outbound::model_page(&page);
    reply.models = page.models.iter().map(outbound::model_info).collect();
    let start = match (request.after, page.continuation) {
        (Some(cursor), master_runtime::PageContinuation::Continued) => cursor.offset(),
        _ => 0,
    };
    while reply.models.len() > 1 && !fits(conn, ServerBody::ModelPage(reply.clone())) {
        reply.models.pop();
        let kept = u32::try_from(reply.models.len()).unwrap_or(u32::MAX);
        reply.next = Some(outbound::model_page_token(ModelPageCursor::new(
            page.generation,
            start.saturating_add(kept),
        )));
    }
    Ok(ServerBody::ModelPage(reply))
}

pub(super) async fn list_local_models(
    conn: &Conn,
    body: &ListLocalModels,
) -> Result<ServerBody, WireError> {
    let report = conn
        .shared
        .runtime
        .list_local_models(body.profile_id)
        .await
        .map_err(failed(conn, Kind::LIST_LOCAL_MODELS))?;
    let (configured_model, profile_revision, status) = report.into_parts();
    let (status, models) = local_models(status);
    Ok(ServerBody::LocalModels(LocalModels {
        profile_id: body.profile_id,
        profile_revision: outbound::profile_revision(profile_revision),
        configured_model: configured_model.as_str().to_owned(),
        status,
        models,
    }))
}

pub(super) async fn probe_local_models(
    conn: &Conn,
    body: &ProbeLocalModels,
) -> Result<ServerBody, WireError> {
    let (base_url, key) = inbound::probe_local_models(body)?;
    let report = conn
        .shared
        .runtime
        .probe_local_models(&base_url, key)
        .await
        .map_err(failed(conn, Kind::PROBE_LOCAL_MODELS))?;
    let (status, models) = local_models(report);
    Ok(ServerBody::ProbedLocalModels(ProbedLocalModels {
        status,
        models,
    }))
}

fn local_models(status: LocalModelsStatus) -> (LocalModelListStatus, Vec<LocalModelW>) {
    match status {
        LocalModelsStatus::Listed(models) if models.len() <= usize::from(MAX_MODEL_PAGE) => (
            LocalModelListStatus::LISTED,
            models
                .iter()
                .map(|model| LocalModelW {
                    id: model.id().as_str().to_owned(),
                    context_window_tokens: model.context_window_tokens(),
                })
                .collect(),
        ),
        failure => (local_model_failure(failure), Vec::new()),
    }
}

fn local_model_failure(status: LocalModelsStatus) -> LocalModelListStatus {
    match status {
        LocalModelsStatus::Listed(_) | LocalModelsStatus::InvalidResponse => {
            LocalModelListStatus::INVALID_RESPONSE
        }
        LocalModelsStatus::Unsupported => LocalModelListStatus::UNSUPPORTED,
        LocalModelsStatus::AuthenticationFailed => LocalModelListStatus::AUTHENTICATION_FAILED,
        LocalModelsStatus::Unavailable => LocalModelListStatus::UNAVAILABLE,
        LocalModelsStatus::TimedOut => LocalModelListStatus::TIMED_OUT,
        LocalModelsStatus::RateLimited => LocalModelListStatus::RATE_LIMITED,
    }
}
