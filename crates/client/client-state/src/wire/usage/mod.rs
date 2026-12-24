//! Context usage to its view.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use protocol::{ContextUsageW, SummaryHoldW, UsageWindowW};

use crate::view::{
    ContextUsage, SummaryHold, TokenBasis, UsageLevel, UsageParts, UsageWindow, WindowSource,
};

pub(crate) fn context_usage(usage: ContextUsageW) -> ContextUsage {
    ContextUsage {
        window: match usage.window {
            UsageWindowW::Known {
                tokens,
                source,
                used_percent,
                summary_percent,
            } => UsageWindow::Known {
                tokens,
                source: WindowSource::from_code(source.get()),
                used_percent,
                summary_percent,
            },
            UsageWindowW::Unknown { assumed } => UsageWindow::Unknown { assumed },
        },
        used: usage.used,
        basis: TokenBasis::from_code(usage.basis.get()),
        reply_reserve: usage.reply_reserve,
        summary_reserve: usage.summary_reserve,
        hold: match usage.hold {
            SummaryHoldW::None => SummaryHold::None,
            SummaryHoldW::UntilFull => SummaryHold::UntilFull,
            SummaryHoldW::Until(tokens) => SummaryHold::Until(tokens),
        },
        summary_at: usage.summary_at,
        until_summary: usage.until_summary,
        level: UsageLevel::from_code(usage.level.get()),
        cached: usage.cached,
        parts: UsageParts {
            instructions: usage.parts.instructions,
            root: usage.parts.root,
            conversation: usage.parts.conversation,
            latest_results: usage.parts.latest_results,
        },
        reads_from: usage.reads_from_turn_id,
        head_seq: usage.head_seq,
        leaf: usage.leaf_turn_id,
        root: usage.context_root_id,
        profile: usage.profile_id,
        model: usage.model,
    }
}
