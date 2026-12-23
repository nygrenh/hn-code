//! Profile flags applied to parameters and OpenRouter settings, checked
//! before anything is sent.
use crate::prelude::*;

use client_state::view::{
    ContextWindow, DataCollection, FallbackPolicy, OpenRouterView, ParameterPolicy, ProfileParams,
    ProviderView, ReasoningChoice, ReasoningVisibility, Retention, WindowSource,
};

use crate::args::{ParamArgs, ProviderArg, ReasoningArg, RoutingArgs};

/// `current` with the parameter flags of `args` applied.
pub(crate) fn params(mut current: ProfileParams, args: &ParamArgs) -> ProfileParams {
    if let Some(tokens) = args.context_window {
        current.context_window = Some(ContextWindow {
            tokens,
            source: WindowSource::User,
        });
    }
    if let Some(tokens) = args.max_output_tokens {
        current.max_output_tokens = Some(tokens);
    }
    if let Some(milli) = args.temperature_milli {
        current.temperature_milli = Some(milli);
    }
    if let Some(reasoning) = args.reasoning {
        current.reasoning = match (reasoning, reasoning.level()) {
            (_, Some(level)) => ReasoningChoice::Effort(level),
            (ReasoningArg::Off, None) => ReasoningChoice::Off,
            (_, None) => ReasoningChoice::Default,
        };
    }
    if let Some(budget) = args.reasoning_budget {
        current.reasoning = ReasoningChoice::Budget(budget);
    }
    if args.hide_reasoning {
        current.reasoning_visibility = ReasoningVisibility::Hidden;
    }
    if args.show_reasoning {
        current.reasoning_visibility = ReasoningVisibility::Shown;
    }
    current
}

/// `current` with the routing flags of `args` applied; a given list replaces
/// the current one.
///
/// # Errors
///
/// [`ErrorKind::Usage`] when a provider is both allowed and ignored, or a sort
/// partition has no sort.
pub(crate) fn routing(
    mut current: OpenRouterView,
    args: RoutingArgs,
) -> Result<OpenRouterView, Error> {
    let replace = |list: &mut Vec<String>, given: Vec<String>| {
        if !given.is_empty() {
            *list = given;
        }
    };
    replace(&mut current.fallback_models, args.fallbacks);
    replace(&mut current.order, args.provider_order);
    replace(&mut current.only, args.only);
    replace(&mut current.ignore, args.ignore);
    if args.no_fallbacks {
        current.allow_fallbacks = Some(FallbackPolicy::Deny);
    }
    if args.require_parameters {
        current.require_parameters = Some(ParameterPolicy::Require);
    }
    if args.deny_data_collection {
        current.data_collection = Some(DataCollection::Deny);
    }
    if args.zdr {
        current.zdr = Some(Retention::ZeroRetentionOnly);
    }
    if !args.quantization.is_empty() {
        current.quantizations = args.quantization.into_iter().map(Into::into).collect();
    }
    if let Some(sort) = args.sort {
        current.sort = Some(sort.into());
    }
    if let Some(partition) = args.sort_partition {
        current.sort_partition = Some(partition.into());
    }
    if let Some(price) = args.max_prompt_price {
        current.max_prompt_price = Some(price);
    }
    if let Some(price) = args.max_completion_price {
        current.max_completion_price = Some(price);
    }
    if let Some(slug) = current
        .only
        .iter()
        .find(|slug| current.ignore.contains(slug))
    {
        return Err(cli_err!(
            Usage,
            format!("provider {slug} is both in --only and --ignore")
        ));
    }
    if current.sort_partition.is_some() && current.sort.is_none() {
        return Err(cli_err!(Usage, "--sort-partition needs --sort"));
    }
    Ok(current)
}

/// The provider of a new profile with its settings.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for routing flags on a provider other than
/// OpenRouter, and as [`routing`].
pub(crate) fn provider(kind: ProviderArg, args: RoutingArgs) -> Result<ProviderView, Error> {
    match kind {
        ProviderArg::Local => Err(cli_err!(
            Usage,
            "use `hn-code setup --provider local` to discover a local model server"
        )),
        ProviderArg::OpenRouter => Ok(ProviderView::OpenRouter(Box::new(routing(
            OpenRouterView::default(),
            args,
        )?))),
        ProviderArg::OpenAi if args.any() => Err(routing_needs_openrouter()),
        ProviderArg::OpenAi => Ok(ProviderView::OpenAi),
    }
}

pub(crate) fn routing_needs_openrouter() -> Error {
    cli_err!(Usage, "routing flags apply only to an OpenRouter profile")
}
