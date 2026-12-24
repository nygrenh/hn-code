//! `work_item_resources`: the declared admission resources.
use crate::prelude::*;

use id_base::ItemId;
use work_queue::{Resource, ResourceKind, ResourceMode, ResourceRequest, ResourceSet};

use crate::columns::{blob, text_from};

const ENTITY: SessionEntity = SessionEntity::WorkItem;

const fn resource_of(kind: ResourceKind) -> Resource {
    match kind {
        ResourceKind::Folder => Resource::Folder,
        ResourceKind::Process => Resource::Process,
        ResourceKind::SessionActive => Resource::SessionActive,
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
        let mode = request.mode().as_str();
        sqlx::query!(
            "INSERT INTO work_item_resources (item_id, resource, mode)
             VALUES (?1, ?2, ?3)",
            id,
            kind,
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
        "SELECT resource, mode FROM work_item_resources WHERE item_id = ?1",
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
            ResourceRequest::new(resource_of(kind), mode).stored(ENTITY, "resource_mode")
        })
        .collect::<StoreResult<Vec<_>>>()?;
    Ok(ResourceSet::new(requests))
}
