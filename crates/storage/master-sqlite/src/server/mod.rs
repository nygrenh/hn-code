//! Model servers. A profile's write creates the row of its server; rows outlive their
//! profiles, so an address that is used again keeps its settings.
use crate::prelude::*;

use catalog::{
    FirstTokenSecs, ModelServer, ModelServerSettings, RequestsAtOnce, Revision, SetModelServer,
};
use id_base::ServerAddress;

use crate::{
    columns::{int_from, queue_order_from, queue_order_text},
    error::not_found,
};

const ENTITY: CatalogEntity = CatalogEntity::ModelServer;

struct ServerRow {
    address: String,
    first_token_secs: i64,
    queue_order: String,
    requests_at_once: Option<i64>,
    revision: i64,
}

impl TryFrom<ServerRow> for ModelServer {
    type Error = catalog::Error;

    fn try_from(row: ServerRow) -> StoreResult<Self> {
        let requests_at_once = row
            .requests_at_once
            .map(|value| {
                let value: u16 = int_from(value, ENTITY, "requests_at_once")?;
                RequestsAtOnce::try_from(value).stored(ENTITY, "requests_at_once")
            })
            .transpose()?;
        let first_token: u32 = int_from(row.first_token_secs, ENTITY, "first_token_secs")?;
        Ok(Self {
            address: address_from(&row.address, ENTITY, "address")?,
            settings: ModelServerSettings {
                requests_at_once,
                order: queue_order_from(&row.queue_order)?,
                first_token: FirstTokenSecs::try_from(first_token)
                    .stored(ENTITY, "first_token_secs")?,
            },
            revision: Revision::try_from(row.revision).stored(ENTITY, "revision")?,
        })
    }
}

impl SqliteMasterStore {
    pub(crate) async fn get_model_server(
        &self,
        address: ServerAddress,
    ) -> StoreResult<ModelServer> {
        let mut tx = self.begin_read().await?;
        load_required(&mut tx, &address).await
    }

    pub(crate) async fn list_model_servers(&self) -> StoreResult<Vec<ModelServer>> {
        let mut tx = self.begin_read().await?;
        sqlx::query_as!(
            ServerRow,
            "SELECT address, requests_at_once, queue_order, first_token_secs, revision
             FROM model_servers
             WHERE address IN (SELECT server_address FROM model_profiles) ORDER BY address"
        )
        .fetch_all(&mut *tx)
        .await
        .sql(ENTITY)?
        .into_iter()
        .map(ModelServer::try_from)
        .collect()
    }

    pub(crate) async fn set_model_server(
        &self,
        command: SetModelServer,
    ) -> StoreResult<ModelServer> {
        let mut tx = self.begin_write().await?;
        let mut server = load_required(&mut tx, &command.address).await?;
        if server.settings == command.settings {
            return Ok(server);
        }
        server.settings = command.settings;
        server.revision = server.revision.next()?;
        let address = server.address.as_str();
        let requests_at_once = requests_column(server.settings);
        let order = queue_order_text(server.settings.order);
        let first_token_secs = i64::from(server.settings.first_token.get());
        let revision = server.revision.get();
        sqlx::query!(
            "UPDATE model_servers SET requests_at_once = ?2, queue_order = ?3,
                first_token_secs = ?4, revision = ?5
             WHERE address = ?1",
            address,
            requests_at_once,
            order,
            first_token_secs,
            revision,
        )
        .execute(&mut *tx)
        .await
        .sql(ENTITY)?;
        tx.commit().await.sql(ENTITY)?;
        Ok(server)
    }
}

/// Parses a stored address that `entity` holds in `detail`.
#[track_caller]
pub(crate) fn address_from(
    text: &str,
    entity: CatalogEntity,
    detail: &'static str,
) -> StoreResult<ServerAddress> {
    text.parse::<ServerAddress>().stored(entity, detail)
}

/// Creates the row of `address` with the defaults when it has none.
pub(crate) async fn ensure_server(
    conn: &mut SqliteConnection,
    address: &ServerAddress,
) -> StoreResult<()> {
    let settings = ModelServerSettings::for_address(address);
    let address = address.as_str();
    let requests_at_once = requests_column(settings);
    let order = queue_order_text(settings.order);
    let first_token_secs = i64::from(settings.first_token.get());
    let revision = Revision::MIN.get();
    sqlx::query!(
        "INSERT INTO model_servers (address, requests_at_once, queue_order, first_token_secs,
            revision)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (address) DO NOTHING",
        address,
        requests_at_once,
        order,
        first_token_secs,
        revision,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

async fn load_required(
    conn: &mut SqliteConnection,
    address: &ServerAddress,
) -> StoreResult<ModelServer> {
    let address = address.as_str();
    sqlx::query_as!(
        ServerRow,
        "SELECT address, requests_at_once, queue_order, first_token_secs, revision
         FROM model_servers WHERE address = ?1",
        address,
    )
    .fetch_optional(conn)
    .await
    .sql(ENTITY)?
    .ok_or_else(|| not_found(ENTITY))?
    .try_into()
}

fn requests_column(settings: ModelServerSettings) -> Option<i64> {
    settings
        .requests_at_once
        .map(|requests| i64::from(requests.get()))
}
