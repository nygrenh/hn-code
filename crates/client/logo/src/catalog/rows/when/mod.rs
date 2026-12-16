//! When a row is eligible.
use crate::prelude::*;

use crate::event::{Answer, Event};
use crate::scene::Scene;
use crate::state::{Activity, Mode};

use super::super::{Ctx, Family};

pub(super) fn always(_: &Ctx<'_>) -> bool {
    true
}

pub(super) fn first_today(ctx: &Ctx<'_>) -> bool {
    ctx.memory.launched != Some(ctx.now.day)
}

pub(super) fn launched_today(ctx: &Ctx<'_>) -> bool {
    !first_today(ctx)
}

pub(super) fn root_before(ctx: &Ctx<'_>) -> bool {
    ctx.memory.root.is_some()
}

pub(super) fn first_root(ctx: &Ctx<'_>) -> bool {
    !root_before(ctx)
}

/// Never right after a real refusal.
pub(super) fn may_refuse(ctx: &Ctx<'_>) -> bool {
    const QUIET: Duration = Duration::from_secs(10 * 60);
    root_before(ctx)
        && ctx
            .memory
            .denied
            .is_none_or(|at| ctx.now.stamp.since(at) > QUIET)
}

pub(super) fn idle(ctx: &Ctx<'_>) -> bool {
    ctx.state.activity == Activity::Idle
}

pub(super) fn working(ctx: &Ctx<'_>) -> bool {
    !idle(ctx)
}

pub(super) fn said_yes(ctx: &Ctx<'_>) -> bool {
    matches!(ctx.event, Event::Answered(Answer::Yes))
}

pub(super) fn said_no(ctx: &Ctx<'_>) -> bool {
    matches!(ctx.event, Event::Answered(Answer::No))
}

pub(super) fn login_shell(ctx: &Ctx<'_>) -> bool {
    ctx.memory.root == Some(Family::Login)
}

pub(super) fn plain_shell(ctx: &Ctx<'_>) -> bool {
    !login_shell(ctx)
}

fn flags(ctx: &Ctx<'_>) -> (bool, bool) {
    let flagged = |scene: &Scene| match scene {
        Scene::Disconnected(p) | Scene::Failed(p, _) | Scene::Working(p) | Scene::Ready(p) => {
            p.mode != Mode::Agent
        }
        Scene::Asking(_) => false,
    };
    (flagged(ctx.from), flagged(ctx.to))
}

pub(super) fn flag_added(ctx: &Ctx<'_>) -> bool {
    flags(ctx) == (false, true)
}

pub(super) fn flag_removed(ctx: &Ctx<'_>) -> bool {
    flags(ctx) == (true, false)
}

pub(super) fn flag_switched(ctx: &Ctx<'_>) -> bool {
    flags(ctx) == (true, true)
}
