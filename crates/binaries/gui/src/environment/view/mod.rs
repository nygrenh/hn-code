//! The environment page, worded by `client-present`.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::{Case, Wording};
use client_state::re_exports::EnvironmentIdentity;
use client_state::view::{
    EnvironmentStateView, IntentReply, ReadRequest, SessionRuleView, SourceState, StaleSource,
};
use iced::Element;
use iced::widget::column;

use crate::app::{App, Message, Severity};
use crate::connection::Clock;
use crate::theme::Type;
use crate::ui::{
    Action, ActionKind, ActionState, Callout, Ctx, Field, FieldState, Modal, ModalSize, Problem,
    Spacing, Tone, para, section,
};

use super::{EnvironmentMsg, EnvironmentPage, Settings, Step};

/// What the page shows.
pub(crate) struct Props<'a> {
    pub(crate) page: &'a EnvironmentPage,
    /// The project's name.
    pub(crate) name: String,
    pub(crate) clock: Clock,
    /// Command rules of the project's recent sessions.
    pub(crate) rules: Vec<SessionRuleView>,
}

impl App {
    pub(crate) fn environment_props<'a>(&'a self, page: &'a EnvironmentPage) -> Props<'a> {
        let project = self.model.list.projects.iter();
        let name = project
            .filter(|project| project.id == page.project)
            .map(|project| client_present::project_name(&project.name).to_string())
            .next()
            .unwrap_or_default();
        // Only the two approvals compare rules.
        let rules = if matches!(page.step, Step::Capture(..) | Step::Clear) {
            self.environment_sessions(page.project)
                .filter_map(|session| {
                    match self
                        .model
                        .remote(&ReadRequest::GetSession(session))
                        .value
                        .as_deref()
                    {
                        Some(IntentReply::SessionDetail(detail)) => {
                            Some(detail.allow_rules.clone())
                        }
                        _ => None,
                    }
                })
                .flatten()
                .collect()
        } else {
            Vec::new()
        };
        Props {
            page,
            name,
            clock: self.clock,
            rules,
        }
    }
}

fn msg(message: EnvironmentMsg) -> Message {
    Message::Environment(message)
}

fn button(label: &'static str, kind: ActionKind, message: EnvironmentMsg, busy: bool) -> Action {
    let state = if busy {
        ActionState::Pending
    } else {
        ActionState::Enabled(msg(message))
    };
    Action::new(label, kind, state)
}

fn callout(tone: Tone, wording: Wording) -> Callout {
    let callout = Callout::new(tone, wording.headline.into_owned());
    match wording.detail {
        Some(detail) => callout.body(detail.into_owned()),
        None => callout,
    }
}

fn trouble(severity: Severity, wording: Wording) -> Problem {
    let problem = Problem::new(severity, wording.headline.into_owned());
    match wording.detail {
        Some(detail) => problem.body(detail.into_owned()),
        None => problem,
    }
}

fn facts<'a>(ctx: Ctx, facts: Vec<(&'static str, String)>) -> Element<'a, Message> {
    column(facts.into_iter().map(|(label, value)| {
        column![
            para(ctx, label, Type::Caption, ctx.pal.muted),
            para(ctx, value, Type::Small, ctx.pal.text)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
        ]
        .spacing(ctx.space(Spacing::Xxs))
        .into()
    }))
    .spacing(ctx.space(Spacing::Sm))
    .into()
}

fn overview<'a>(ctx: Ctx, props: &Props<'a>) -> Element<'a, Message> {
    let page = props.page;
    let Some(view) = &page.view else {
        return para(ctx, "Reading the environment", Type::Body, ctx.pal.muted).into();
    };
    let busy = page.busy();
    let source = page.source_state();
    let wording = client_present::environment_state(view, source);
    let mut body = column![].spacing(ctx.space(Spacing::Lg));
    let active = view.active().map(|active| &active.captured);
    let unusable = view.status == client_state::view::EnvironmentStatus::Unavailable;
    let refuses = view
        .active()
        .is_some_and(|active| active.stale == StaleSource::Refuse);
    body = body.push(match active {
        Some(captured) if source == SourceState::Changed && refuses && !unusable => {
            let keep = EnvironmentMsg::ReviewCapture(captured.identity, StaleSource::Accept);
            trouble(Severity::Warning, wording)
                .actions([button(
                    "Use the old one anyway",
                    ActionKind::Secondary,
                    keep,
                    busy,
                )])
                .view(ctx)
        }
        Some(_) if unusable => trouble(Severity::Error, wording).view(ctx),
        _ => callout(Tone::Neutral, wording).view(ctx),
    });
    let Some(state) = &view.state else {
        return body.into();
    };
    body = body.push(capture(ctx, props, state, busy));
    if let Some(waiting) = view.waiting() {
        let review = EnvironmentMsg::ReviewCapture(waiting.identity, StaleSource::Refuse);
        body = body.push(
            callout(
                Tone::Info,
                client_present::waiting_capture(waiting, |at| props.clock.when(at)),
            )
            .actions([button("Review", ActionKind::Primary, review, busy)])
            .view(ctx),
        );
    }
    if let Some(active) = active {
        let active = facts(ctx, client_present::capture_facts(active));
        body = body.push(section(ctx, "In use", active));
    }
    let next = vec![
        ("Dev shell", state.shell.clone()),
        ("Inputs", client_present::all_inputs(&state.inputs)),
    ];
    body.push(section(ctx, "Next capture", facts(ctx, next)))
        .into()
}

/// The running or failed attempt, or nothing.
fn capture<'a>(
    ctx: Ctx,
    props: &Props<'_>,
    state: &EnvironmentStateView,
    busy: bool,
) -> Option<Element<'a, Message>> {
    let wording = client_present::capture_state(&state.capture, |at| props.clock.when(at))?;
    let running = matches!(
        state.capture,
        client_state::view::CaptureStateView::Running { .. }
    );
    Some(if running {
        callout(Tone::Info, wording)
            .actions([button(
                "Cancel capture",
                ActionKind::Secondary,
                EnvironmentMsg::CancelCapture,
                busy,
            )])
            .view(ctx)
    } else {
        trouble(Severity::Error, wording).view(ctx)
    })
}

fn settings<'a>(ctx: Ctx, settings: &Settings) -> Element<'a, Message> {
    let save = msg(EnvironmentMsg::SaveSettings);
    column![
        Field::new(
            ctx,
            "Dev shell",
            "default",
            &settings.shell,
            FieldState::Editable(Box::new(|text| msg(EnvironmentMsg::Shell(text)))),
        )
        .on_submit(save.clone()),
        Field::new(
            ctx,
            "Files and folders it reads",
            "nix, rust-toolchain.toml",
            &settings.inputs,
            FieldState::Editable(Box::new(|text| msg(EnvironmentMsg::Inputs(text)))),
        )
        .hint("Separate paths with commas. flake.nix and flake.lock always belong to them.")
        .on_submit(save),
    ]
    .spacing(ctx.space(Spacing::Lg))
    .into()
}

fn source_review<'a>(ctx: Ctx, page: &EnvironmentPage) -> Element<'a, Message> {
    match &page.inspected {
        Some(Ok(source)) => column![
            callout(Tone::Warning, client_present::capture_warning()).view(ctx),
            facts(ctx, client_present::source_facts(source)),
        ]
        .spacing(ctx.space(Spacing::Lg))
        .into(),
        Some(Err(failure)) => trouble(
            Severity::Error,
            client_present::environment_failure(failure, None),
        )
        .actions([button(
            "Look again",
            ActionKind::Secondary,
            EnvironmentMsg::ReviewSource,
            page.inspecting(),
        )])
        .view(ctx),
        None => para(ctx, "Reading the files", Type::Body, ctx.pal.muted).into(),
    }
}

/// Which command rules stop applying once commands use `next`.
fn rules_left<'a>(
    ctx: Ctx,
    props: &Props<'_>,
    next: Option<EnvironmentIdentity>,
) -> Option<Element<'a, Message>> {
    let wording = client_present::inactive_rules(&props.rules, next)?;
    let mut lines: Vec<String> = Vec::new();
    for rule in props.rules.iter().filter(|rule| !rule.applies_in(next)) {
        let why = client_present::inactive_rule(rule, next).and_then(|why| why.detail);
        let line = format!(
            "{}. {}",
            crate::projects::wizard::describe_existing(rule),
            why.unwrap_or_default()
        );
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    let body = wording
        .detail
        .map(std::borrow::Cow::into_owned)
        .into_iter()
        .chain(lines)
        .collect::<Vec<_>>()
        .join("\n");
    let callout = Callout::new(Tone::Warning, "These command rules will not apply");
    Some(callout.body(body).view(ctx))
}

fn capture_review<'a>(
    ctx: Ctx,
    props: &Props<'_>,
    (identity, stale): (EnvironmentIdentity, StaleSource),
) -> Element<'a, Message> {
    let view = props.page.view.as_ref();
    let Some(captured) = view.and_then(|view| view.capture_of(identity)) else {
        let gone = client_state::view::EnvironmentProblem::NotKept;
        return trouble(Severity::Error, client_present::environment_problem(gone)).view(ctx);
    };
    let tone = match stale {
        StaleSource::Refuse => Tone::Info,
        StaleSource::Accept => Tone::Warning,
    };
    column![
        callout(tone, client_present::activation_effect(stale)).view(ctx),
        facts(ctx, client_present::capture_facts(captured)),
    ]
    .push(rules_left(ctx, props, Some(identity)))
    .spacing(ctx.space(Spacing::Lg))
    .into()
}

pub(crate) fn body<'a>(ctx: Ctx, props: &Props<'a>) -> Element<'a, Message> {
    let page = props.page;
    let step = match &page.step {
        Step::Overview => overview(ctx, props),
        Step::Settings(typed) => settings(ctx, typed),
        Step::Source => source_review(ctx, page),
        Step::Capture(identity, stale) => capture_review(ctx, props, (*identity, *stale)),
        Step::Clear => column![callout(Tone::Warning, client_present::clear_effect()).view(ctx)]
            .push(rules_left(ctx, props, None))
            .spacing(ctx.space(Spacing::Lg))
            .into(),
    };
    let mut body = column![].spacing(ctx.space(Spacing::Lg));
    if let Some(failure) = &page.failure {
        body = body.push(
            trouble(
                Severity::Error,
                client_present::environment_failure(failure, None),
            )
            .actions([button(
                "Read again",
                ActionKind::Secondary,
                EnvironmentMsg::Refresh,
                page.busy(),
            )])
            .view(ctx),
        );
    }
    body.push(step).into()
}

fn footer(page: &EnvironmentPage) -> Vec<Action> {
    let busy = page.busy();
    let back = || button("Back", ActionKind::Secondary, EnvironmentMsg::Back, busy);
    match &page.step {
        Step::Overview => {
            let mut actions = Vec::new();
            if let Some(view) = &page.view {
                let configured = view.state.is_some();
                if configured && !view.capture_running() {
                    let review = EnvironmentMsg::ReviewSource;
                    let kind = if view.waiting().is_some() {
                        ActionKind::Secondary
                    } else {
                        ActionKind::Primary
                    };
                    actions.push(button("Capture…", kind, review, busy));
                }
                let (label, kind) = if configured {
                    ("Change inputs", ActionKind::Secondary)
                } else {
                    ("Set up", ActionKind::Primary)
                };
                actions.push(button(label, kind, EnvironmentMsg::Configure, busy));
                if configured {
                    let ask = EnvironmentMsg::AskClear;
                    actions.push(button("Clear", ActionKind::Ghost, ask, busy));
                }
            }
            actions.push(Action::new(
                "Done",
                ActionKind::Secondary,
                ActionState::Enabled(Message::DismissLayer),
            ));
            actions
        }
        Step::Settings(settings) => {
            let save = if settings.complete() || busy {
                button(
                    "Save",
                    ActionKind::Primary,
                    EnvironmentMsg::SaveSettings,
                    busy,
                )
            } else {
                let missing = Wording::label("Name a dev shell");
                Action::new("Save", ActionKind::Primary, ActionState::Disabled(missing))
            };
            vec![save, back()]
        }
        Step::Source => {
            let mut actions = Vec::new();
            if matches!(page.inspected, Some(Ok(_))) {
                let waiting = busy || page.inspecting();
                actions.push(button(
                    "Capture",
                    ActionKind::Primary,
                    EnvironmentMsg::Capture,
                    waiting,
                ));
            }
            actions.push(back());
            actions
        }
        Step::Capture(_, stale) => {
            let label = match stale {
                StaleSource::Refuse => "Use it for commands",
                StaleSource::Accept => "Use the old one",
            };
            let activate = EnvironmentMsg::Activate;
            vec![button(label, ActionKind::Primary, activate, busy), back()]
        }
        Step::Clear => vec![
            button("Clear", ActionKind::Danger, EnvironmentMsg::Clear, busy),
            back(),
        ],
    }
}

pub(crate) fn view<'a>(ctx: Ctx, props: &Props<'a>) -> Element<'a, Message> {
    let title = client_present::environment_title().headline(Case::Sentence);
    let title = if props.name.is_empty() {
        title
    } else {
        format!("{title}: {}", props.name)
    };
    Modal::new(
        ctx,
        title,
        ModalSize::Medium,
        body(ctx, props),
        footer(props.page),
        Some(Message::DismissLayer),
    )
    .into()
}
