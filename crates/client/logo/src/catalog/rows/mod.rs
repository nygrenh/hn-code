//! The table. Order within a moment does not matter; weights do.
use crate::prelude::*;

use crate::cadence::Pace;
use crate::event::{Answer, Event, Moment};
use crate::scene::Scene;
use crate::state::{Activity, Mode};
use crate::step::{Arrival, Step};
use crate::text::Reason;
use crate::timeline::Effect;

use super::{Ctx, Disruption, Family, Login, Play, Prefix, Route, Tier, Variant, VariantId};

const fn row(id: &'static str, moment: Moment, tier: Tier, play: Play) -> Variant {
    Variant {
        id: VariantId(id),
        moment,
        tier,
        weight: 1,
        cooldown: Duration::ZERO,
        disruption: Disruption::Quiet,
        when: always,
        play,
    }
}

const fn script(
    id: &'static str,
    moment: Moment,
    tier: Tier,
    steps: fn(&Ctx<'_>) -> Vec<Step>,
) -> Variant {
    row(id, moment, tier, Play::Script(steps))
}

const fn root(id: &'static str, tier: Tier, weight: u64, route: Route) -> Variant {
    Variant {
        weight,
        disruption: Disruption::Types,
        when: root_before,
        ..row(id, Moment::RootIn, tier, Play::Root(route))
    }
}

impl Variant {
    const fn weighted(self, weight: u64) -> Self {
        Self { weight, ..self }
    }

    const fn when(self, when: fn(&Ctx<'_>) -> bool) -> Self {
        Self { when, ..self }
    }

    const fn types(self) -> Self {
        Self {
            disruption: Disruption::Types,
            ..self
        }
    }

    const fn prints(self) -> Self {
        Self {
            disruption: Disruption::Prints,
            ..self
        }
    }
}

fn always(_: &Ctx<'_>) -> bool {
    true
}

fn first_today(ctx: &Ctx<'_>) -> bool {
    ctx.memory.launched != Some(ctx.now.day)
}

fn launched_today(ctx: &Ctx<'_>) -> bool {
    !first_today(ctx)
}

fn root_before(ctx: &Ctx<'_>) -> bool {
    ctx.memory.root.is_some()
}

fn first_root(ctx: &Ctx<'_>) -> bool {
    !root_before(ctx)
}

/// Never right after a real refusal.
fn may_refuse(ctx: &Ctx<'_>) -> bool {
    const QUIET: Duration = Duration::from_secs(10 * 60);
    root_before(ctx)
        && ctx
            .memory
            .denied
            .is_none_or(|at| ctx.now.stamp.since(at) > QUIET)
}

fn idle(ctx: &Ctx<'_>) -> bool {
    ctx.state.activity == Activity::Idle
}

fn working(ctx: &Ctx<'_>) -> bool {
    !idle(ctx)
}

fn said_yes(ctx: &Ctx<'_>) -> bool {
    matches!(ctx.event, Event::Answered(Answer::Yes))
}

fn said_no(ctx: &Ctx<'_>) -> bool {
    matches!(ctx.event, Event::Answered(Answer::No))
}

fn login_shell(ctx: &Ctx<'_>) -> bool {
    ctx.memory.root == Some(Family::Login)
}

fn plain_shell(ctx: &Ctx<'_>) -> bool {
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

fn flag_added(ctx: &Ctx<'_>) -> bool {
    flags(ctx) == (false, true)
}

fn flag_removed(ctx: &Ctx<'_>) -> bool {
    flags(ctx) == (true, false)
}

fn flag_switched(ctx: &Ctx<'_>) -> bool {
    flags(ctx) == (true, true)
}

const fn yes_no(answer: Answer) -> &'static str {
    match answer {
        Answer::Yes => "y",
        Answer::No => "n",
    }
}

fn still(_: &Ctx<'_>) -> Vec<Step> {
    Vec::new()
}

fn answered(echo: &'static str) -> Vec<Step> {
    vec![Step::Echo(echo), Step::Wait(ms(550)), Step::Feed]
}

fn ask(arrival: Arrival) -> Vec<Step> {
    vec![
        Step::Bell,
        Step::Wait(ms(150)),
        Step::Feed,
        Step::Question(arrival),
    ]
}

fn ask_next(ctx: &Ctx<'_>) -> Vec<Step> {
    let mut steps = if let Event::AskedNext(Some(answer)) = ctx.event {
        vec![Step::Echo(yes_no(answer)), Step::Wait(ms(400))]
    } else {
        Vec::new()
    };
    steps.extend([Step::Feed, Step::Question(Arrival::Printed)]);
    steps
}

fn fail_line(ctx: &Ctx<'_>) -> Vec<Step> {
    let reason = if let Event::Failed(reason) = ctx.event {
        reason
    } else {
        Reason::Unknown
    };
    vec![
        Step::Bell,
        Step::Feed,
        Step::Print(reason.line(), ms(1000)),
        Step::Feed,
    ]
}

fn leave_root(word: &'static str) -> Vec<Step> {
    vec![
        Step::Feed,
        Step::Type(word, Pace::Fast),
        Step::Wait(Pace::Fast.enter()),
        Step::Feed,
    ]
}

fn degauss(_: &Ctx<'_>) -> Vec<Step> {
    vec![Step::Fx(Effect::Degauss, ms(420))]
}

fn decrypt(_: &Ctx<'_>) -> Vec<Step> {
    vec![Step::Scramble]
}

fn crt_on(_: &Ctx<'_>) -> Vec<Step> {
    vec![Step::Fx(Effect::PowerOn, ms(260))]
}

pub(super) static ROWS: &[Variant] = &[
    script("L-draw", Moment::Launch, Tier::Base, still).when(launched_today),
    script("L-crt", Moment::Launch, Tier::Base, crt_on)
        .weighted(9)
        .when(first_today),
    script("L-type", Moment::Launch, Tier::Common, |_| {
        vec![Step::Clear, Step::Type("hn-code", Pace::Calm)]
    })
    .types(),
    script("L-decrypt", Moment::Launch, Tier::Rare, decrypt),
    script("W-go", Moment::WorkStart, Tier::Base, still),
    script("D-feed", Moment::WorkDone, Tier::Base, |_| {
        vec![Step::Wait(ms(200)), Step::Feed]
    }),
    script("D-settle", Moment::WorkDone, Tier::Base, still),
    script("A1", Moment::Ask, Tier::Base, |_| ask(Arrival::Printed)).weighted(3),
    script("A2", Moment::Ask, Tier::Common, |_| ask(Arrival::Machine)),
    script("A4", Moment::AskNext, Tier::Base, ask_next),
    script("Y1", Moment::Answer, Tier::Base, |_| answered("y")).when(said_yes),
    script("N1", Moment::Answer, Tier::Base, |_| answered("n")).when(said_no),
    script("X-fail", Moment::Fail, Tier::Base, fail_line)
        .when(idle)
        .prints(),
    script("X-fail-busy", Moment::Fail, Tier::Base, |_| {
        vec![Step::Bell, Step::Feed]
    })
    .when(working),
    script("I-c", Moment::Interrupt, Tier::Base, |_| {
        vec![Step::Caret, Step::Wait(ms(600)), Step::Feed]
    }),
    root("R-front", Tier::Base, 5, Route::Front(Prefix::Sudo)),
    root("R-typo", Tier::Uncommon, 1, Route::Typo(Prefix::Sudo)),
    root("R-login", Tier::Common, 2, Route::Fresh(Login::SudoI)),
    root("R-su", Tier::Uncommon, 2, Route::Fresh(Login::Su)),
    Variant {
        when: first_root,
        ..root("R-lecture", Tier::Base, 1, Route::Lecture(Prefix::Sudo))
    }
    .prints(),
    Variant {
        when: may_refuse,
        cooldown: Duration::from_secs(7 * 24 * 60 * 60),
        ..root("R-incident", Tier::Rare, 1, Route::Incident(Prefix::Sudo))
    }
    .prints(),
    script("Q-exit", Moment::RootOut, Tier::Base, |_| {
        leave_root("exit")
    })
    .when(plain_shell)
    .types(),
    script("Q-logout", Moment::RootOut, Tier::Base, |_| {
        leave_root("logout")
    })
    .when(login_shell)
    .types(),
    script("M-type", Moment::ModeChange, Tier::Base, |_| {
        vec![Step::TypeFlag(Pace::Calm)]
    })
    .when(flag_added)
    .types(),
    script("M-leave", Moment::ModeChange, Tier::Base, |_| {
        vec![Step::EraseFlag]
    })
    .when(flag_removed)
    .types(),
    script("M-switch", Moment::ModeChange, Tier::Base, |_| {
        vec![Step::EraseFlag, Step::TypeFlag(Pace::Fast)]
    })
    .when(flag_switched)
    .types(),
    script("S-clear", Moment::NewSession, Tier::Base, |_| {
        vec![Step::Blank(ms(180))]
    }),
    script("S-degauss", Moment::Theme, Tier::Base, degauss),
    script("S-plain", Moment::Theme, Tier::Base, still),
    script("N-stopped", Moment::MasterStop, Tier::Base, |_| {
        vec![Step::Fx(Effect::PowerOff, ms(450)), Step::Blank(ms(300))]
    }),
    script("N-retype", Moment::Reconnect, Tier::Base, |_| {
        vec![Step::Clear, Step::Type("hn-code", Pace::Fast)]
    })
    .types(),
    script("N-decrypt", Moment::Reconnect, Tier::Uncommon, decrypt),
    script("C-degauss", Moment::Idle, Tier::Rare, degauss),
    script("C-decrypt", Moment::Idle, Tier::Rare, decrypt),
    script("C-crt", Moment::Idle, Tier::Rare, crt_on),
];
