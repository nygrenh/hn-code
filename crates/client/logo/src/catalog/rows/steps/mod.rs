//! The scripts the rows share.
use crate::prelude::*;

use crate::cadence::Pace;
use crate::event::{Answer, Event};
use crate::step::{Arrival, Step};
use crate::text::Reason;
use crate::timeline::Effect;

use super::super::Ctx;

const fn yes_no(answer: Answer) -> &'static str {
    match answer {
        Answer::Yes => "y",
        Answer::No => "n",
    }
}

pub(super) fn still(_: &Ctx<'_>) -> Vec<Step> {
    Vec::new()
}

pub(super) fn answered(echo: &'static str) -> Vec<Step> {
    vec![Step::Echo(echo), Step::Wait(ms(550)), Step::Feed]
}

pub(super) fn ask(arrival: Arrival) -> Vec<Step> {
    vec![
        Step::Bell,
        Step::Wait(ms(150)),
        Step::Feed,
        Step::Question(arrival),
    ]
}

pub(super) fn ask_next(ctx: &Ctx<'_>) -> Vec<Step> {
    let mut steps = if let Event::AskedNext(Some(answer)) = ctx.event {
        vec![Step::Echo(yes_no(answer)), Step::Wait(ms(400))]
    } else {
        Vec::new()
    };
    steps.extend([Step::Feed, Step::Question(Arrival::Printed)]);
    steps
}

pub(super) fn fail_line(ctx: &Ctx<'_>) -> Vec<Step> {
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

pub(super) fn leave_root(word: &'static str) -> Vec<Step> {
    vec![
        Step::Feed,
        Step::Type(word, Pace::Fast),
        Step::Wait(Pace::Fast.enter()),
        Step::Feed,
    ]
}

pub(super) fn degauss(_: &Ctx<'_>) -> Vec<Step> {
    vec![Step::Fx(Effect::Degauss, ms(420))]
}

pub(super) fn decrypt(_: &Ctx<'_>) -> Vec<Step> {
    vec![Step::Scramble]
}

pub(super) fn crt_on(_: &Ctx<'_>) -> Vec<Step> {
    vec![Step::Fx(Effect::PowerOn, ms(260))]
}
