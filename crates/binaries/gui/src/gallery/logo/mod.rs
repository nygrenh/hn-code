//! The prompt logo under review: fire what the app would, or force one variant.
use crate::prelude::*;

use std::sync::Arc;
use std::time::Instant;

use client_logo::{
    Action as Asked, Activity, Answer, ApprovalKey, Cells, Cue, Day, Director, Failure, Link,
    Memory, Mode, Moment, Motion, Now, Object, Pending, Reason, Seed, Show, Stage, Stamp, State,
    Tick, Toggle, Trust, VariantId, Viewing, Visibility, rehearse, variants,
};
use iced::widget::{column, container};
use iced::{Element, Fill};

use crate::app::Message;
use crate::logo::LogoMsg;
use crate::theme::{self, Radius, Type};
use crate::ui::{Action, ActionKind, ActionState, Ctx, Logo, Spacing};

use super::{group, strip};

/// Something the app could report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Fire {
    Launch,
    Work,
    Done,
    Ask,
    Yes,
    No,
    Fail,
    Interrupt,
    Root,
    Plan,
    ReadOnly,
    NewSession,
    Theme,
    Connection,
    StopMaster,
}

const FIRES: [(Fire, &str); 15] = [
    (Fire::Launch, "Launch"),
    (Fire::Work, "Work starts"),
    (Fire::Done, "Work done"),
    (Fire::Ask, "Ask"),
    (Fire::Yes, "Answer yes"),
    (Fire::No, "Answer no"),
    (Fire::Fail, "Fail"),
    (Fire::Interrupt, "Interrupt"),
    (Fire::Root, "Root on/off"),
    (Fire::Plan, "Plan on/off"),
    (Fire::ReadOnly, "Read-only on/off"),
    (Fire::NewSession, "New session"),
    (Fire::Theme, "Theme"),
    (Fire::Connection, "Disconnect/reconnect"),
    (Fire::StopMaster, "Stop master"),
];

const WIDTHS: [Cells; 4] = [
    Cells::SIDEBAR,
    Cells::new(20),
    Cells::new(16),
    Cells::COLLAPSED,
];

#[derive(Clone, Debug)]
pub(crate) enum LabMsg {
    Fire(Fire),
    Force(VariantId),
    Width(Cells),
    Motion(Motion),
    Wake,
}

/// A director of its own, so reviewing changes nothing the app remembers.
#[derive(Debug)]
pub(crate) struct Lab {
    director: Director,
    epoch: Instant,
    viewing: Viewing,
    forced: Option<Show>,
    approvals: u128,
}

impl Lab {
    pub(crate) fn new() -> Self {
        let viewing = Viewing::default();
        let memory = Memory {
            seed: crate::logo::seed(),
            ..Memory::default()
        };
        Self {
            director: Director::new(State::default(), memory, viewing, Now::default()),
            epoch: Instant::now(),
            viewing,
            forced: None,
            approvals: 0,
        }
    }

    fn now(&self) -> Now {
        let since = self.epoch.elapsed();
        Now {
            tick: Tick::new(since),
            stamp: Stamp::new(since.as_secs()),
            day: Day::new(0),
        }
    }

    pub(crate) fn update(&mut self, message: LabMsg) {
        let now = self.now();
        match message {
            LabMsg::Fire(fire) => self.fire(fire, now),
            LabMsg::Force(id) => self.force(id, now),
            LabMsg::Width(cells) => self.viewing.cells = cells,
            LabMsg::Motion(motion) => self.viewing.motion = motion,
            LabMsg::Wake => {
                if self.forced.take().is_none() {
                    self.director.wake(now);
                }
            }
        }
        self.director.view(self.viewing, now);
    }

    fn force(&mut self, id: VariantId, now: Now) {
        let seed =
            Seed(self.director.memory().seed.0 ^ u64::from(now.tick.since_epoch().subsec_nanos()));
        self.forced = rehearse(id, self.viewing.cells, self.viewing.motion, seed).map(|timeline| {
            let wake = now.tick.after(timeline.duration());
            Show {
                stage: Stage::Playing {
                    timeline: Arc::new(timeline),
                    started: now.tick,
                },
                wake: Some(wake),
            }
        });
    }

    fn fire(&mut self, fire: Fire, now: Now) {
        self.forced = None;
        let mut state = self.director.state().clone();
        let mut cues = Vec::new();
        let flip = |mode: Mode, to: Mode| if mode == to { Mode::Agent } else { to };
        match fire {
            Fire::Launch => cues.push(Cue::Launched),
            Fire::Work => state.activity = Activity::Working,
            Fire::Done => state.activity = Activity::Idle,
            Fire::Ask => {
                self.approvals += 1;
                state.activity = Activity::Working;
                state.pending = Some(Pending {
                    key: ApprovalKey(self.approvals),
                    action: Asked::Run(Object::program("cargo")),
                });
            }
            Fire::Yes | Fire::No => {
                state.pending = None;
                cues.push(Cue::Answered(if fire == Fire::Yes {
                    Answer::Yes
                } else {
                    Answer::No
                }));
            }
            Fire::Fail => {
                state.activity = Activity::Idle;
                state.failure = Failure::Unseen;
                cues.push(Cue::Failed(Reason::TimedOut));
            }
            Fire::Interrupt => {
                state.activity = Activity::Idle;
                cues.push(Cue::Interrupted);
            }
            Fire::Root => {
                state.trust = match state.trust {
                    Trust::Ask => Trust::Root,
                    Trust::Root => Trust::Ask,
                };
                cues.push(Cue::ByUser(Toggle::Trust));
            }
            Fire::Plan => {
                state.mode = flip(state.mode, Mode::Plan);
                cues.push(Cue::ByUser(Toggle::Mode));
            }
            Fire::ReadOnly => {
                state.mode = flip(state.mode, Mode::ReadOnly);
                cues.push(Cue::ByUser(Toggle::Mode));
            }
            Fire::NewSession => {
                state.failure = Failure::Clear;
                cues.push(Cue::NewSession);
            }
            Fire::Theme => cues.push(Cue::ThemeSwitched),
            Fire::Connection => {
                state.link = match state.link {
                    Link::Up => Link::Down,
                    Link::Down => Link::Up,
                };
            }
            Fire::StopMaster => {
                state.link = Link::Down;
                cues.push(Cue::MasterStopped);
            }
        }
        // Repeated clicks on a toggle must not be damped here.
        if matches!(fire, Fire::Root | Fire::Plan | Fire::ReadOnly | Fire::Theme) {
            self.director = Director::new(
                self.director.state().clone(),
                self.director.memory().clone(),
                self.viewing,
                now,
            );
        }
        self.director.observe(state, &cues, now);
    }

    pub(crate) fn view<'a>(&'a self, ctx: Ctx) -> Element<'a, Message> {
        let show = self.forced.clone().unwrap_or_else(|| self.director.show());
        let preview = |large: bool| {
            let logo = Logo::new(ctx, show.clone(), self.epoch)
                .cells(self.viewing.cells)
                .on_wake(lab(LabMsg::Wake));
            let logo = if large { logo.large(ctx) } else { logo };
            container(logo)
                .padding(ctx.space(Spacing::Md))
                .style(theme::bordered(
                    ctx.pal,
                    ctx.pal.sidebar,
                    ctx.radius(Radius::Md),
                ))
        };
        let widths = WIDTHS.map(|cells| {
            button(
                ctx,
                format!("W {}", cells.get()),
                LabMsg::Width(cells),
                self.viewing.cells == cells,
            )
        });
        let reduced = self.viewing.motion == Motion::Reduced;
        let motion = button(
            ctx,
            "Reduce motion",
            LabMsg::Motion(if reduced {
                Motion::Full
            } else {
                Motion::Reduced
            }),
            reduced,
        );
        let fires = FIRES.map(|(fire, name)| button(ctx, name, LabMsg::Fire(fire), false));
        let moments = Moment::ALL.into_iter().filter_map(|moment| {
            let forced: Vec<_> = variants()
                .filter(|info| info.moment == moment)
                .map(|info| button(ctx, info.id.name(), LabMsg::Force(info.id), false))
                .collect();
            (!forced.is_empty()).then(|| {
                column![
                    ctx.label(moment.name(), Type::Caption, ctx.pal.muted),
                    strip(ctx, forced),
                ]
                .spacing(ctx.space(Spacing::Xxs))
                .width(Fill)
                .into()
            })
        });
        let items = [
            strip(ctx, [preview(false).into(), preview(true).into()]),
            strip(ctx, widths.into_iter().chain([motion])),
            strip(ctx, fires),
        ];
        group(ctx, "Prompt logo", items.into_iter().chain(moments))
    }
}

fn lab(message: LabMsg) -> Message {
    Message::Logo(LogoMsg::Lab(message))
}

fn button<'a>(
    ctx: Ctx,
    name: impl Into<String>,
    message: LabMsg,
    selected: bool,
) -> Element<'a, Message> {
    let state = ActionState::Enabled(lab(message));
    Action::new(name.into(), ActionKind::Secondary, state)
        .selected(selected)
        .view(ctx)
}
