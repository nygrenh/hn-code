//! `work_item_resources`: the declared admission resources.
use crate::prelude::*;

use id_base::ItemId;
use work_queue::{Resource, ResourceKind, ResourceMode, ResourceRequest, ResourceSet};

use crate::{
    columns::{blob, text_from},
    error::corrupt,
};

const ENTITY: SessionEntity = SessionEntity::WorkItem;

/// Returns `resource_key`: the id's hex for a keyed resource, else empty.
fn key_text(resource: &Resource) -> String {
    match resource {
        Resource::Repo(project) => serde_base::hex::encode(project.as_bytes()),
        Resource::Model(profile) => serde_base::hex::encode(profile.as_bytes()),
        Resource::Worktree | Resource::Process | Resource::SessionActive => String::new(),
    }
}

fn key_from<T: From<[u8; 16]>>(key: &str) -> StoreResult<T> {
    serde_base::hex::decode_array::<16>(key)
        .map(T::from)
        .stored(ENTITY, "resource_key")
}

fn resource_from(kind: ResourceKind, key: &str) -> StoreResult<Resource> {
    match (kind, key) {
        (ResourceKind::Worktree, "") => Ok(Resource::Worktree),
        (ResourceKind::Process, "") => Ok(Resource::Process),
        (ResourceKind::SessionActive, "") => Ok(Resource::SessionActive),
        (ResourceKind::Repo, key) => Ok(Resource::Repo(key_from(key)?)),
        (ResourceKind::Model, key) => Ok(Resource::Model(key_from(key)?)),
        _ => Err(corrupt(ENTITY, "resource_key")),
    }
}

pub(super) async fn insert_resources(
    conn: &mut SqliteConnection,
    item: ItemId,
    resources: &ResourceSet,
) -> StoreResult<()> {
    let id = blob(&item);
    for request in resources.iter() {
        let kind = request.resource().kind().as_str();
        let key = key_text(request.resource());
        let mode = request.mode().as_str();
        sqlx::query!(
            "INSERT INTO work_item_resources (item_id, resource, resource_key, mode)
             VALUES (?1, ?2, ?3, ?4)",
            id,
            kind,
            key,
            mode,
        )
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    }
    Ok(())
}

pub(super) async fn delete_resources(conn: &mut SqliteConnection, item: ItemId) -> StoreResult<()> {
    let id = blob(&item);
    sqlx::query!("DELETE FROM work_item_resources WHERE item_id = ?1", id)
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    Ok(())
}

pub(super) async fn read_resources(
    conn: &mut SqliteConnection,
    item: ItemId,
) -> StoreResult<ResourceSet> {
    let id = blob(&item);
    let rows = sqlx::query!(
        "SELECT resource, resource_key, mode FROM work_item_resources WHERE item_id = ?1",
        id,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    let requests = rows
        .into_iter()
        .map(|row| {
            let kind: ResourceKind = text_from(&row.resource, ENTITY, "resource")?;
            let mode: ResourceMode = text_from(&row.mode, ENTITY, "mode")?;
            ResourceRequest::new(resource_from(kind, &row.resource_key)?, mode)
                .stored(ENTITY, "resource_mode")
        })
        .collect::<StoreResult<Vec<_>>>()?;
    Ok(ResourceSet::new(requests))
}
