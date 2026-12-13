//! `hn-code models ls`: a provider's catalogue, paged from the master's cache.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::view::{
    CatalogRefresh, Intent, IntentReply, MAX_MODEL_PAGE, ModelPageView, ModelParam, ModelView,
    ModelsQuery, PageReset, ReadRequest,
};

use super::{connect, unexpected};
use crate::args::ModelsLs;
use crate::client::Client;
use crate::config::Settings;
use crate::output;

/// Lists up to `--limit` models, reading as many pages as that takes.
///
/// # Errors
///
/// Connection and request failures, including an unavailable catalogue.
pub(crate) async fn list(
    settings: &Settings,
    wanted: Option<&str>,
    args: ModelsLs,
    json: bool,
) -> Result<Exit, Error> {
    if args.provider == crate::args::ProviderArg::Local {
        return Err(cli_err!(
            Usage,
            "use `hn-code setup --provider local` to discover a local model server"
        ));
    }
    let (mut client, master) = connect(settings, wanted).await?;
    let result = read_models(&mut client, master, &args).await;
    client.shutdown().await;
    let (models, last) = result?;
    if json {
        output::json_line(&output::model_list(&models, &last))?;
    } else {
        for model in &models {
            output::line(&output::model_text(model))?;
        }
    }
    Ok(Exit::Success)
}

/// Pages until `limit` models are read or the catalogue ends. A page that
/// restarted on a newer catalogue drops the models read before it.
async fn read_models(
    client: &mut Client,
    master: MasterId,
    args: &ModelsLs,
) -> Result<(Vec<ModelView>, ModelPageView), Error> {
    let limit = usize::from(args.limit);
    let mut require = Vec::new();
    if args.tools {
        require.push(ModelParam::Tools);
    }
    if args.reasoning {
        require.push(ModelParam::Reasoning);
    }
    let mut query = ModelsQuery {
        provider: args.provider.into(),
        text: args.query.clone(),
        require,
        refresh: if args.refresh {
            CatalogRefresh::Refresh
        } else {
            CatalogRefresh::Cached
        },
        after: None,
        limit: MAX_MODEL_PAGE,
    };
    // Each restart costs at most one extra pass over the pages.
    let mut budget = limit.div_ceil(usize::from(MAX_MODEL_PAGE)) * 2 + 2;
    let mut models = Vec::new();
    loop {
        let remaining = limit.saturating_sub(models.len());
        query.limit = u16::try_from(remaining)
            .unwrap_or(MAX_MODEL_PAGE)
            .clamp(1, MAX_MODEL_PAGE);
        let read = Intent::Read(ReadRequest::ListModels(master, query.clone()));
        let IntentReply::Models(page) = client.request(read).await? else {
            return Err(unexpected());
        };
        let mut page = *page;
        if page.reset == PageReset::Reset {
            models.clear();
        }
        models.append(&mut page.models);
        models.truncate(limit);
        budget = budget.saturating_sub(1);
        // A refresh is asked for once; later pages read the same snapshot.
        query.refresh = CatalogRefresh::Cached;
        match page.next.take() {
            Some(next) if models.len() < limit && budget > 0 => query.after = Some(next),
            _ => return Ok((models, page)),
        }
    }
}
