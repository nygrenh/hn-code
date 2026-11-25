//! Reasoning choices match the selected provider's profile validation rules.
use crate::prelude::*;

use client_state::view::{ReasoningChoice, ReasoningLevel};

use crate::args::ProviderArg;
use crate::commands::setup::{choices, prompt::Session};

fn offered(provider: ProviderArg) -> Vec<(&'static str, ReasoningChoice)> {
    let mut rows = vec![
        ("Provider default", ReasoningChoice::Default),
        ("Off", ReasoningChoice::Off),
        ("Minimal", ReasoningChoice::Effort(ReasoningLevel::Minimal)),
        ("Low", ReasoningChoice::Effort(ReasoningLevel::Low)),
        ("Medium", ReasoningChoice::Effort(ReasoningLevel::Medium)),
        ("High", ReasoningChoice::Effort(ReasoningLevel::High)),
    ];
    if provider == ProviderArg::OpenRouter {
        rows.extend([
            ("Extra high", ReasoningChoice::Effort(ReasoningLevel::XHigh)),
            ("Maximum", ReasoningChoice::Effort(ReasoningLevel::Max)),
        ]);
    }
    rows
}

pub(super) async fn read(
    prompts: &mut Session,
    provider: ProviderArg,
) -> Result<(ReasoningChoice, &'static str), Error> {
    let rows = offered(provider);
    let labels = rows
        .iter()
        .map(|(label, _)| (*label).to_owned())
        .collect::<Vec<_>>();
    let index = choices::choose(prompts, "reasoning", &labels).await?;
    let (label, choice) = rows
        .get(index)
        .copied()
        .ok_or_else(|| cli_err!(Usage, "choose a listed reasoning option"))?;
    Ok((choice, label))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_off_is_explicit_and_router_only_efforts_are_excluded() {
        let rows = offered(ProviderArg::OpenAi);
        assert_eq!(
            rows.first().map(|(_, choice)| *choice),
            Some(ReasoningChoice::Default)
        );
        assert_eq!(
            rows.get(1).map(|(_, choice)| *choice),
            Some(ReasoningChoice::Off)
        );
        assert!(!rows.iter().any(|(_, value)| matches!(
            value,
            ReasoningChoice::Effort(ReasoningLevel::XHigh | ReasoningLevel::Max)
                | ReasoningChoice::Budget(_)
        )));
        let router = offered(ProviderArg::OpenRouter);
        for level in [ReasoningLevel::XHigh, ReasoningLevel::Max] {
            assert!(
                router
                    .iter()
                    .any(|(_, value)| *value == ReasoningChoice::Effort(level))
            );
        }
    }
}
