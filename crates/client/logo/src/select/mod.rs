//! Which variant plays: eligibility, no-repeat, rarity and weighted draw. No playback.
use crate::prelude::*;

use crate::catalog::{Ctx, Disruption, Variant, rows};
use crate::compile::compile;
use crate::event::Priority;
use crate::rng::Rng;
use crate::state::{Activity, Failure};
use crate::timeline::Timeline;
use crate::units::Cells;

fn eligible(variant: &Variant, ctx: &Ctx<'_>) -> bool {
    let moment = ctx.event.moment();
    if variant.moment != moment || !(variant.when)(ctx) {
        return false;
    }
    let rested = |since: Option<Duration>, gap| since.is_none_or(|since| since >= gap);
    let tier_rested = ctx
        .memory
        .tiers
        .get(&variant.tier)
        .map(|at| ctx.now.stamp.since(*at));
    if !rested(
        ctx.memory.since(variant.id, ctx.now.stamp),
        variant.cooldown,
    ) || !rested(tier_rested, variant.tier.gap())
    {
        return false;
    }
    let state = ctx.state;
    let quiet_line = state.pending.is_none() && state.activity == Activity::Idle;
    match variant.disruption {
        Disruption::Quiet => true,
        // While busy only the user's own click may be seen typing.
        Disruption::Types => {
            state.pending.is_none() && (quiet_line || moment.priority() == Priority::Echo)
        }
        // A failure's own line is the one thing printed beside its `[1]`.
        Disruption::Prints => {
            quiet_line && (state.failure == Failure::Clear || moment.priority() > Priority::Echo)
        }
    }
}

/// Drops the latest half of the pool, unless that would leave nothing to choose.
fn without_recent<'a>(pool: Vec<&'a Variant>, ctx: &Ctx<'_>) -> Vec<&'a Variant> {
    if pool.len() <= 2 {
        return pool;
    }
    let Some(recent) = ctx.memory.recent.get(&ctx.event.moment()) else {
        return pool;
    };
    let barred = recent.iter().rev().take(pool.len().div_ceil(2));
    let barred: Vec<_> = barred.collect();
    let fresh: Vec<_> = pool
        .iter()
        .copied()
        .filter(|variant| !barred.contains(&&variant.id))
        .collect();
    if fresh.is_empty() { pool } else { fresh }
}

/// Picks a variant whose every frame fits, and compiles it.
pub(crate) fn choose(
    ctx: &Ctx<'_>,
    cells: Cells,
    rng: &mut Rng,
) -> Option<(&'static Variant, Timeline)> {
    let pool = rows().iter().filter(|v| eligible(v, ctx)).collect();
    let mut pool = without_recent(pool, ctx);
    loop {
        let variant = *rng.weighted(&pool, |v| v.weight * v.tier.weight())?;
        let steps = variant.script(ctx, rng);
        let timeline = compile(&steps, ctx.from, ctx.to, cells, rng);
        if timeline.fits(cells) {
            return Some((variant, timeline));
        }
        pool.retain(|other| other.id != variant.id);
    }
}
