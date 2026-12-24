//! Type, actions, inputs and chips.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use iced::widget::{column, text_editor};
use iced::{Element, Fill};

use crate::app::Message;
use crate::icons::Icon;
use crate::settings::Accent;
use crate::theme::Type;
use crate::ui::{
    Action, ActionKind, ActionState, Chip, Choice, Ctx, Editor, EditorHeight, EditorState, Field,
    FieldState, ListRow, Meter, Spacing, Swatch, SwitchState, Tip, Tone, badge, choice, select,
    swatches, switch,
};

use super::{FOCUS_ID, group, sample, strip};

const KINDS: [(&str, ActionKind); 4] = [
    ("Primary", ActionKind::Primary),
    ("Secondary", ActionKind::Secondary),
    ("Ghost", ActionKind::Ghost),
    ("Danger", ActionKind::Danger),
];

fn on() -> ActionState {
    ActionState::Enabled(Message::Noop)
}

fn off() -> ActionState {
    ActionState::Disabled(Wording::label("Not available yet"))
}

pub(super) fn view<'a>(ctx: Ctx, editor: &'a text_editor::Content) -> Element<'a, Message> {
    column![
        type_scale(ctx),
        actions(ctx),
        chips(ctx),
        inputs(ctx, editor),
    ]
    .spacing(ctx.space(Spacing::Xxl))
    .into()
}

fn type_scale<'a>(ctx: Ctx) -> Element<'a, Message> {
    group(
        ctx,
        "Type",
        [
            sample(ctx, Type::Display, "Display: let's get you coding"),
            sample(ctx, Type::Title, "Title: what are we building?"),
            sample(ctx, Type::Heading, "Heading: open a project"),
            sample(ctx, Type::Subhead, "Subhead: model"),
            sample(
                ctx,
                Type::Prose,
                "Prose: the discount is subtracted as an amount.",
            ),
            sample(
                ctx,
                Type::Body,
                "Body: ask a question or describe a change.",
            ),
            sample(ctx, Type::Small, "Small: commands are not sandboxed."),
            sample(
                ctx,
                Type::Caption,
                "Caption: changed calc.py in your project",
            ),
            sample(ctx, Type::Micro, "Micro: RECENT"),
        ],
    )
}

fn actions<'a>(ctx: Ctx) -> Element<'a, Message> {
    let states = KINDS.map(|(name, kind)| {
        strip(
            ctx,
            [
                Action::new(name, kind, on()).view(ctx),
                Action::new("With icon", kind, on())
                    .icon(Icon::Plus)
                    .view(ctx),
                Action::new("Selected", kind, on()).selected(true).view(ctx),
                Action::new("Disabled", kind, off()).view(ctx),
                Action::new("Pending", kind, ActionState::Pending).view(ctx),
                Action::icon_only(Icon::Search, Tip::new("Search"), kind, on()).view(ctx),
            ],
        )
    });
    let focus = strip(
        ctx,
        [
            Action::new("Keyboard focus", ActionKind::Secondary, on())
                .id(FOCUS_ID)
                .view(ctx),
            Action::new("Selected, not focused", ActionKind::Secondary, on())
                .selected(true)
                .checked(true)
                .view(ctx),
        ],
    );
    let main = strip(
        ctx,
        [Action::new("Start coding", ActionKind::Primary, on())
            .width(Fill)
            .tall()
            .view(ctx)],
    );
    let main_off = strip(
        ctx,
        [Action::new("Start coding", ActionKind::Primary, off())
            .width(Fill)
            .tall()
            .view(ctx)],
    );
    let composer = strip(
        ctx,
        [
            Action::icon_only(Icon::ArrowUp, Tip::new("Send"), ActionKind::Primary, on()).view(ctx),
            Action::icon_only(Icon::ArrowUp, Tip::new("Send"), ActionKind::Primary, off())
                .view(ctx),
            Action::new("Stop", ActionKind::Secondary, on())
                .icon(Icon::Square)
                .view(ctx),
        ],
    );
    group(
        ctx,
        "Actions",
        states.into_iter().chain([focus, main, main_off, composer]),
    )
}

fn chips<'a>(ctx: Ctx) -> Element<'a, Message> {
    group(
        ctx,
        "Chips and badges",
        [
            strip(
                ctx,
                [
                    Chip::new("qwen4-35b-a3b", on())
                        .icon(Icon::Sparkles)
                        .menu(false)
                        .view(ctx),
                    Chip::new("Do the work", on())
                        .icon(Icon::Pencil)
                        .menu(true)
                        .view(ctx),
                    Chip::new("Asks before commands", on())
                        .icon(Icon::Shield)
                        .tone(Tone::Warning)
                        .menu(false)
                        .view(ctx),
                    Chip::new("No menu", on()).view(ctx),
                    Chip::new("Disabled", off()).menu(false).view(ctx),
                ],
            ),
            strip(ctx, meters(ctx)),
            strip(
                ctx,
                [
                    badge(ctx, "3", Tone::Neutral),
                    badge(ctx, "Working", Tone::Info),
                    badge(ctx, "2 passed", Tone::Success),
                    badge(ctx, "Needs you", Tone::Warning),
                    badge(ctx, "Failed", Tone::Danger),
                ],
            ),
        ],
    )
}

fn meters<'a>(ctx: Ctx) -> [Element<'a, Message>; 7] {
    let meter = |figure: &str| Meter::new(figure, format!("Used: {figure}"), Message::Noop);
    [
        meter("41%").percent(Some(41)).view(ctx),
        meter("41%").percent(Some(41)).open(true).view(ctx),
        meter("41%").percent(Some(41)).old(true).view(ctx),
        meter("67%")
            .percent(Some(67))
            .mark(Some("!"), Tone::Warning)
            .view(ctx),
        meter("100%")
            .percent(Some(100))
            .mark(Some("x"), Tone::Danger)
            .view(ctx),
        meter("0%").percent(Some(0)).view(ctx),
        meter("53k").view(ctx),
    ]
}

fn inputs<'a>(ctx: Ctx, editor: &'a text_editor::Content) -> Element<'a, Message> {
    let edit = || FieldState::Editable(Box::new(|_| Message::Noop));
    let field = |f: Field<'a>| Element::from(f);
    let options = ["Small", "Medium", "Large"];
    group(
        ctx,
        "Inputs",
        [
            field(Field::new(ctx, "Name", "Placeholder", "", edit()).hint("A hint under it")),
            field(Field::new(
                ctx,
                "Address",
                "",
                "http://localhost:8080",
                edit(),
            )),
            field(Field::new(ctx, "API key", "", "secret", edit()).secure(true)),
            field(
                Field::new(ctx, "Folder", "", "~/missing", edit())
                    .error("That folder does not exist."),
            ),
            field(Field::new(
                ctx,
                "Locked",
                "",
                "value",
                FieldState::Disabled(Wording::label("Set by the server")),
            )),
            strip(
                ctx,
                [
                    switch(
                        ctx,
                        "On",
                        true,
                        SwitchState::Enabled(Box::new(|_| Message::Noop)),
                    ),
                    switch(
                        ctx,
                        "Off",
                        false,
                        SwitchState::Enabled(Box::new(|_| Message::Noop)),
                    ),
                    switch(
                        ctx,
                        "Disabled",
                        false,
                        SwitchState::Disabled(Wording::label("Needs a model")),
                    ),
                ],
            ),
            strip(
                ctx,
                [
                    select(
                        ctx,
                        "Size",
                        options,
                        Some(&"Medium"),
                        |o| (*o).to_owned(),
                        |_| Message::Noop,
                        Wording::label("Nothing to pick"),
                    ),
                    choice(ctx, options.map(|o| Choice::new(o, on())), Some(1)),
                ],
            ),
            choice(
                ctx,
                [
                    Choice::new("Ask me first", on()).detail("hn-code asks before it edits."),
                    Choice::new("Let it edit", on()).detail("Edits need no answer."),
                ],
                Some(0),
            ),
            swatches(
                ctx,
                Accent::ALL.map(|a| {
                    let pal = crate::theme::Pal::themed(ctx.pal.dark, a);
                    Swatch {
                        label: a.name().to_owned(),
                        color: pal.accent,
                        on: pal.on_accent,
                        state: on(),
                    }
                }),
                Some(0),
            ),
            Editor::new(
                ctx,
                editor,
                EditorState::Editable(Box::new(|_| Message::Noop)),
            )
            .height(EditorHeight::Panel)
            .into(),
            ListRow::new(
                ctx,
                "A list row",
                [Action::new("Open", ActionKind::Secondary, on())],
            )
            .status("Ready", ctx.pal.green)
            .meta("updated just now")
            .badge("local")
            .into(),
        ],
    )
}
