//! Context usage to its wire DTO. The percentages are made here, so no client divides.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use protocol::{
    ContextUsageW, SummaryHoldW, TokenBasisCode, UsageLevelCode, UsagePartsW, UsageWindowW,
    WindowSourceCode,
};
use session_runtime::{
    ContextUsageView,
    re_exports::{ContextUsage, ContextWindow, SummaryHold, TokenBasis, UsageLevel, WindowSource},
};

pub(crate) fn context_usage(view: &ContextUsageView) -> ContextUsageW {
    let usage = &view.usage;
    ContextUsageW {
        window: window(usage),
        used: usage.used.tokens,
        basis: match usage.used.basis {
            TokenBasis::Reported => TokenBasisCode::REPORTED,
            TokenBasis::Adjusted => TokenBasisCode::ADJUSTED,
            TokenBasis::Estimated => TokenBasisCode::ESTIMATED,
        },
        reply_reserve: usage.reply_reserve,
        summary_reserve: usage.summary_reserve,
        hold: match usage.hold {
            SummaryHold::None => SummaryHoldW::None,
            SummaryHold::UntilFull => SummaryHoldW::UntilFull,
            SummaryHold::Until(tokens) => SummaryHoldW::Until(tokens),
        },
        summary_at: usage.summary_at,
        until_summary: usage.until_summary,
        level: match usage.level {
            UsageLevel::Plenty => UsageLevelCode::PLENTY,
            UsageLevel::Near => UsageLevelCode::NEAR,
            UsageLevel::Due => UsageLevelCode::DUE,
            UsageLevel::Full => UsageLevelCode::FULL,
        },
        cached: usage.cached,
        parts: UsagePartsW {
            instructions: usage.parts.instructions,
            root: usage.parts.root,
            conversation: usage.parts.conversation,
            latest_results: usage.parts.latest_results,
        },
        reads_from_turn_id: usage.reads_from,
        head_seq: view.head_seq.get(),
        leaf_turn_id: view.leaf,
        context_root_id: view.root,
        profile_id: view.profile_id,
        model: view.model.as_str().to_owned(),
    }
}

fn window(usage: &ContextUsage) -> UsageWindowW {
    match (usage.window, usage.used_percent(), usage.summary_percent()) {
        (ContextWindow::Known { tokens, source }, Some(used_percent), Some(summary_percent)) => {
            UsageWindowW::Known {
                tokens,
                source: match source {
                    WindowSource::User => WindowSourceCode::USER,
                    WindowSource::Catalogue => WindowSourceCode::CATALOGUE,
                    WindowSource::Server => WindowSourceCode::SERVER,
                },
                used_percent,
                summary_percent,
            }
        }
        // Without percentages there is no known size to divide by.
        (
            ContextWindow::Known {
                tokens: assumed, ..
            }
            | ContextWindow::Unknown { assumed },
            ..,
        ) => UsageWindowW::Unknown { assumed },
    }
}
