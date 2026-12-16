//! The table. Order within a moment does not matter; weights do.
use crate::prelude::*;

use crate::cadence::Pace;
use crate::event::{Answer, Moment};
use crate::step::{Arrival, Step};
use crate::timeline::Effect;

use super::{Ctx, Disruption, Login, Play, Prefix, Route, Tier, Variant, VariantId};

use steps::{answered, ask, ask_next, crt_on, decrypt, degauss, fail_line, leave_root, still};
use when::{
    always, first_root, first_today, flag_added, flag_removed, flag_switched, idle, launched_today,
    login_shell, may_refuse, plain_shell, root_before, said_no, said_yes, working,
};

mod steps;
mod when;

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
    script("Y1", Moment::Answer, Tier::Base, |_| answered(Answer::Yes)).when(said_yes),
    script("N1", Moment::Answer, Tier::Base, |_| answered(Answer::No)).when(said_no),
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
