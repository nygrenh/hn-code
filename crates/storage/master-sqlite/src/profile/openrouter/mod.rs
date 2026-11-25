//! OpenRouter settings rows: one `openrouter_profiles` row plus ordered lists.
use crate::prelude::*;

use catalog::{
    FallbackModels, LatencyMillis, MaxPrice, ModelName, OpenRouterSettings, ProviderKind,
    ProviderRouting, ProviderRoutingParts, ProviderSettings, ProviderSlug, Quantization,
    RoutingSort, SortBy, SortPartition, TokensPerSecond,
};
use id_base::ProfileId;
use money_base::PicoUsd;

use crate::{
    columns::{
        data_collection_from, data_collection_text, fallback_policy_from, fallback_policy_text,
        int_from, parameter_policy_from, parameter_policy_text, retention_policy_from,
        retention_policy_text,
    },
    error::{corrupt, invalid},
};

use super::ENTITY;

struct SettingsRow {
    allow_fallbacks: String,
    data_collection: String,
    max_price_completion: Option<i64>,
    max_price_prompt: Option<i64>,
    preferred_max_latency: Option<i64>,
    preferred_min_throughput: Option<i64>,
    require_parameters: String,
    sort_by: Option<String>,
    sort_partition: Option<String>,
    zdr: String,
}

/// Loads the settings of a profile of `kind`.
///
/// An OpenRouter profile without its settings row is `Corrupt`; the schema keeps
/// other kinds from having one.
pub(super) async fn load(
    conn: &mut SqliteConnection,
    profile_id: ProfileId,
    kind: ProviderKind,
) -> StoreResult<ProviderSettings> {
    match kind {
        ProviderKind::OpenAi => Ok(ProviderSettings::OpenAi),
        ProviderKind::OpenRouter => load_openrouter(conn, profile_id)
            .await
            .map(ProviderSettings::OpenRouter),
    }
}

/// Replaces the stored settings of `profile_id` with `provider`'s.
pub(super) async fn store(
    conn: &mut SqliteConnection,
    profile_id: ProfileId,
    provider: &ProviderSettings,
) -> StoreResult<()> {
    let id = profile_id.as_bytes().as_slice();
    sqlx::query!("DELETE FROM openrouter_profiles WHERE profile_id = ?1", id)
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    let ProviderSettings::OpenRouter(settings) = provider else {
        return Ok(());
    };
    let routing = settings.routing().parts();
    let allow_fallbacks = fallback_policy_text(routing.allow_fallbacks);
    let require_parameters = parameter_policy_text(routing.require_parameters);
    let data_collection = data_collection_text(routing.data_collection);
    let zdr = retention_policy_text(routing.zdr);
    let sort_by = routing.sort.map(|sort| sort.by.as_str());
    let sort_partition = routing.sort.map(|sort| sort.partition.as_str());
    let prompt = price_column(routing.max_price.and_then(MaxPrice::prompt))?;
    let completion = price_column(routing.max_price.and_then(MaxPrice::completion))?;
    let throughput = routing
        .preferred_min_throughput
        .map(|value| i64::from(value.get()));
    let latency = routing
        .preferred_max_latency
        .map(|value| i64::from(value.get()));
    sqlx::query!(
        "INSERT INTO openrouter_profiles (profile_id, allow_fallbacks, require_parameters,
            data_collection, zdr, sort_by, sort_partition, max_price_prompt,
            max_price_completion, preferred_min_throughput, preferred_max_latency)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        id,
        allow_fallbacks,
        require_parameters,
        data_collection,
        zdr,
        sort_by,
        sort_partition,
        prompt,
        completion,
        throughput,
        latency,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    for (list, slugs) in [
        ("order", &routing.order),
        ("only", &routing.only),
        ("ignore", &routing.ignore),
    ] {
        for (position, slug) in (0_i64..).zip(slugs) {
            let slug = slug.as_str();
            sqlx::query!(
                "INSERT INTO openrouter_profile_slugs (profile_id, list, position, slug)
                 VALUES (?1, ?2, ?3, ?4)",
                id,
                list,
                position,
                slug,
            )
            .execute(&mut *conn)
            .await
            .sql(ENTITY)?;
        }
    }
    for (position, quantization) in (0_i64..).zip(&routing.quantizations) {
        let quantization = quantization.as_str();
        sqlx::query!(
            "INSERT INTO openrouter_profile_quantizations (profile_id, position, quantization)
             VALUES (?1, ?2, ?3)",
            id,
            position,
            quantization,
        )
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    }
    for (position, model) in (0_i64..).zip(settings.fallback_models().as_slice()) {
        let model = model.as_str();
        sqlx::query!(
            "INSERT INTO openrouter_fallback_models (profile_id, position, model)
             VALUES (?1, ?2, ?3)",
            id,
            position,
            model,
        )
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    }
    Ok(())
}

async fn load_openrouter(
    conn: &mut SqliteConnection,
    profile_id: ProfileId,
) -> StoreResult<OpenRouterSettings> {
    let id = profile_id.as_bytes().as_slice();
    let row = sqlx::query_as!(
        SettingsRow,
        "SELECT allow_fallbacks, require_parameters, data_collection, zdr, sort_by,
            sort_partition, max_price_prompt, max_price_completion, preferred_min_throughput,
            preferred_max_latency
         FROM openrouter_profiles WHERE profile_id = ?1",
        id,
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?
    .ok_or_else(|| corrupt(ENTITY, "openrouter_settings"))?;
    let mut parts = ProviderRoutingParts {
        allow_fallbacks: fallback_policy_from(&row.allow_fallbacks)?,
        require_parameters: parameter_policy_from(&row.require_parameters)?,
        data_collection: data_collection_from(&row.data_collection)?,
        zdr: retention_policy_from(&row.zdr)?,
        sort: sort_from(row.sort_by.as_deref(), row.sort_partition.as_deref())?,
        max_price: max_price_from(row.max_price_prompt, row.max_price_completion)?,
        preferred_min_throughput: row
            .preferred_min_throughput
            .map(|value| {
                let value: u32 = int_from(value, ENTITY, "preferred_min_throughput")?;
                TokensPerSecond::try_from(value).stored(ENTITY, "preferred_min_throughput")
            })
            .transpose()?,
        preferred_max_latency: row
            .preferred_max_latency
            .map(|value| {
                let value: u32 = int_from(value, ENTITY, "preferred_max_latency")?;
                LatencyMillis::try_from(value).stored(ENTITY, "preferred_max_latency")
            })
            .transpose()?,
        ..ProviderRoutingParts::default()
    };
    let slugs = sqlx::query!(
        "SELECT list, slug FROM openrouter_profile_slugs WHERE profile_id = ?1
         ORDER BY list, position",
        id,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    for row in slugs {
        let slug = ProviderSlug::try_from(row.slug).stored(ENTITY, "provider_slug")?;
        match row.list.as_str() {
            "order" => parts.order.push(slug),
            "only" => parts.only.push(slug),
            "ignore" => parts.ignore.push(slug),
            _ => return Err(corrupt(ENTITY, "provider_slug_list")),
        }
    }
    parts.quantizations = sqlx::query_scalar!(
        "SELECT quantization FROM openrouter_profile_quantizations WHERE profile_id = ?1
         ORDER BY position",
        id,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?
    .iter()
    .map(|text| Quantization::try_from(text.as_str()).stored(ENTITY, "quantization"))
    .collect::<StoreResult<_>>()?;
    let fallbacks = sqlx::query_scalar!(
        "SELECT model FROM openrouter_fallback_models WHERE profile_id = ?1 ORDER BY position",
        id,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?
    .into_iter()
    .map(|model| ModelName::try_from(model).stored(ENTITY, "fallback_models"))
    .collect::<StoreResult<Vec<_>>>()?;
    Ok(OpenRouterSettings::new(
        FallbackModels::try_from(fallbacks).stored(ENTITY, "fallback_models")?,
        ProviderRouting::new(parts).stored(ENTITY, "provider_routing")?,
    ))
}

#[track_caller]
fn max_price_from(prompt: Option<i64>, completion: Option<i64>) -> StoreResult<Option<MaxPrice>> {
    let price = |value: Option<i64>| {
        value
            .map(|value| int_from(value, ENTITY, "max_price").map(PicoUsd::from_pico))
            .transpose()
    };
    let (prompt, completion) = (price(prompt)?, price(completion)?);
    if prompt.is_none() && completion.is_none() {
        return Ok(None);
    }
    MaxPrice::new(prompt, completion)
        .stored(ENTITY, "max_price")
        .map(Some)
}

/// Stores a price as SQLite `INTEGER`; amounts above `i64::MAX` pico-USD are refused.
#[track_caller]
fn price_column(price: Option<PicoUsd>) -> StoreResult<Option<i64>> {
    price
        .map(|price| {
            i64::try_from(price.as_pico())
                .map_err(|_source| invalid("max_price", "max price is too large to store"))
        })
        .transpose()
}

#[track_caller]
fn sort_from(by: Option<&str>, partition: Option<&str>) -> StoreResult<Option<RoutingSort>> {
    match (by, partition) {
        (None, None) => Ok(None),
        (Some(by), Some(partition)) => Ok(Some(RoutingSort {
            by: SortBy::try_from(by).stored(ENTITY, "sort_by")?,
            partition: SortPartition::try_from(partition).stored(ENTITY, "sort_partition")?,
        })),
        _ => Err(corrupt(ENTITY, "sort")),
    }
}
