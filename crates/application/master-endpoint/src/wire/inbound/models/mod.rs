//! `ListModels` to a runtime catalogue read.
use crate::prelude::*;

use agent::{ModelParam, SupportedParams};
use catalog::{PageLimit, ProviderKind};
use master_runtime::{CatalogGeneration, ModelPageCursor, ModelQuery, ModelSearch, RefreshPolicy};
use protocol::{MAX_MODEL_PAGE, ModelParamCode, PageToken, RefreshCatalog, WireError};

use super::{check, provider_kind};
use crate::wire::errors::malformed_request;

/// Bytes of a model page token: generation (8) and offset (4).
pub(crate) const MODEL_TOKEN_LEN: usize = 12;

/// A checked `ListModels`.
#[derive(Debug)]
pub(crate) struct ModelsRequest {
    pub(crate) kind: ProviderKind,
    pub(crate) query: ModelQuery,
    pub(crate) after: Option<ModelPageCursor>,
    pub(crate) limit: PageLimit,
}

pub(crate) fn list_models(body: &protocol::ListModels) -> Result<ModelsRequest, WireError> {
    if body.limit == 0 || body.limit > MAX_MODEL_PAGE {
        return Err(malformed_request("limit"));
    }
    let require = body
        .require
        .iter()
        .map(|code| model_param(*code))
        .collect::<Result<SupportedParams, _>>()?;
    Ok(ModelsRequest {
        kind: provider_kind(body.provider_kind)?,
        query: ModelQuery {
            search: body
                .query
                .as_deref()
                .map(|text| check("query", ModelSearch::try_from(text)))
                .transpose()?,
            require,
            refresh: match body.refresh {
                RefreshCatalog::CACHED => RefreshPolicy::Cached,
                RefreshCatalog::REFRESH => RefreshPolicy::Refresh,
                _ => return Err(malformed_request("refresh")),
            },
        },
        after: body.after.as_ref().map(cursor).transpose()?,
        limit: check("limit", PageLimit::try_from(body.limit))?,
    })
}

/// The cursor of a token from `outbound::model_page_token`. Any well-formed value is
/// accepted: the runtime restarts paging on another generation.
fn cursor(token: &PageToken) -> Result<ModelPageCursor, WireError> {
    let (generation, offset) = token
        .as_bytes()
        .split_first_chunk::<8>()
        .ok_or_else(|| malformed_request("after"))?;
    let offset: [u8; 4] = offset
        .try_into()
        .map_err(|_length| malformed_request("after"))?;
    Ok(ModelPageCursor::new(
        CatalogGeneration::from(u64::from_be_bytes(*generation)),
        u32::from_be_bytes(offset),
    ))
}

fn model_param(code: ModelParamCode) -> Result<ModelParam, WireError> {
    Ok(match code {
        ModelParamCode::TOOLS => ModelParam::Tools,
        ModelParamCode::TOOL_CHOICE => ModelParam::ToolChoice,
        ModelParamCode::REASONING => ModelParam::Reasoning,
        ModelParamCode::INCLUDE_REASONING => ModelParam::IncludeReasoning,
        ModelParamCode::TEMPERATURE => ModelParam::Temperature,
        ModelParamCode::MAX_TOKENS => ModelParam::MaxTokens,
        ModelParamCode::STRUCTURED_OUTPUTS => ModelParam::StructuredOutputs,
        ModelParamCode::RESPONSE_FORMAT => ModelParam::ResponseFormat,
        ModelParamCode::SEED => ModelParam::Seed,
        ModelParamCode::TOP_P => ModelParam::TopP,
        _ => return Err(malformed_request("require")),
    })
}
