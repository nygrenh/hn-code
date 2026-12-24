//! What the agent says and does: thoughts, tool rows, diffs and approvals.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use iced::widget::column;
use iced::{Element, Fill};

use crate::app::Message;
use crate::diff::{DiffKind, DiffLine, stats};
use crate::icons::Icon;
use crate::theme::Type;
use crate::ui::{
    Action, ActionKind, ActionState, ApprovalCard, BubbleAction, Chip, CodeBlock, Ctx, DiffView,
    Spacing, Thought, Tone, ToolResult, ToolRow, bubble, markdown, markdown_parsed,
};

use super::{group, strip};

fn msg() -> Message {
    Message::Noop
}

fn action(label: &str, kind: ActionKind) -> Action {
    Action::new(label, kind, ActionState::Enabled(msg()))
}

fn edit() -> Vec<DiffLine> {
    [
        (DiffKind::Ctx, "def total(items, discount_percent):"),
        (DiffKind::Ctx, "    subtotal = sum(items)"),
        (DiffKind::Del, "    return subtotal - discount_percent"),
        (
            DiffKind::Add,
            "    return subtotal * (1 - discount_percent / 100)",
        ),
        (DiffKind::Ctx, ""),
    ]
    .map(|(kind, text)| (kind, text.to_owned()))
    .to_vec()
}

pub(super) fn view<'a>(ctx: Ctx) -> Element<'a, Message> {
    column![
        messages(ctx),
        prose(ctx),
        code(ctx),
        thoughts(ctx),
        rows(ctx),
        diffs(ctx),
        approvals(ctx),
        working(ctx),
        chips(ctx)
    ]
    .spacing(ctx.space(Spacing::Xxl))
    .into()
}

const PROSE: &str = "# A heading\n\nSome *emphasis*, **strong** text, `inline code` and a \
[link](https://example.com) in a paragraph that is long enough to wrap onto a second line.\n\n\
## Lists\n\n- First\n- Second\n  - Nested\n\n1. One\n2. Two\n\n> A quote that \
carries on.\n\n| Name | Value |\n| --- | ---: |\n| width | 12 |\n| height | 40 |\n\n---\n\n```rust\nfn main() {}\n```";

fn messages<'a>(ctx: Ctx) -> Element<'a, Message> {
    let said = markdown_parsed(
        ctx,
        "fix the failing test",
        "gallery-message",
        Type::Prose,
        ctx.pal.text,
        iced::Length::Shrink,
    );
    let actions = [
        (Icon::Copy, "Copy message"),
        (Icon::Pencil, "Edit and resend"),
    ];
    group(
        ctx,
        "Messages",
        [bubble(
            ctx,
            said,
            actions.map(|(icon, tip)| BubbleAction {
                icon,
                tip,
                state: ActionState::Enabled(msg()),
                id: Some(format!("gallery-{tip}")),
            }),
        )],
    )
}

fn prose<'a>(ctx: Ctx) -> Element<'a, Message> {
    group(
        ctx,
        "Markdown",
        [markdown(
            ctx,
            PROSE,
            "gallery-markdown",
            Type::Prose,
            ctx.pal.text,
        )],
    )
}

fn code<'a>(ctx: Ctx) -> Element<'a, Message> {
    let long = (1..=14)
        .map(|n| format!("let value_{n} = compute({n});"))
        .collect::<Vec<_>>()
        .join("\n");
    group(
        ctx,
        "Code block",
        [
            CodeBlock::new(ctx, "echo hello", "gallery-plain").into(),
            CodeBlock::new(ctx, "fn main() {\n    println!(\"hi\");\n}", "gallery-rust")
                .language(Some("rust".to_owned()))
                .into(),
            CodeBlock::new(ctx, long.clone(), "gallery-folded")
                .fold(false, msg())
                .into(),
            CodeBlock::new(ctx, long, "gallery-open")
                .fold(true, msg())
                .into(),
        ],
    )
}

fn thoughts<'a>(ctx: Ctx) -> Element<'a, Message> {
    let text = "The discount is subtracted as an amount. It should be a percentage, \
                so I will change the calculation and run the tests again.";
    group(
        ctx,
        "Thought",
        [
            Thought::new(text, false, msg()).view(ctx),
            Thought::new(text, true, msg()).view(ctx),
        ],
    )
}

fn output<'a>(ctx: Ctx, text: &str) -> Element<'a, Message> {
    CodeBlock::new(ctx, text, "gallery-output").into()
}

fn rows<'a>(ctx: Ctx) -> Element<'a, Message> {
    let lines = edit();
    let (added, removed) = stats(&lines);
    let edited = ToolRow::new(Icon::Pencil, "Edited", "calc.py")
        .result(ToolResult::Changes { added, removed })
        .disclosure(true, msg())
        .body(DiffView::new(&lines).view(ctx))
        .view(ctx);
    group(
        ctx,
        "Tool rows",
        [
            ToolRow::new(Icon::File, "Read", "calc.py, test_calc.py")
                .disclosure(false, msg())
                .view(ctx),
            edited,
            ToolRow::new(Icon::Terminal, "Ran", "python3 -m unittest")
                .result(ToolResult::Text {
                    label: "2 passed".to_owned(),
                    tone: Tone::Success,
                    icon: Some(Icon::Check),
                })
                .disclosure(true, msg())
                .body(output(ctx, "..\n----------\nRan 2 tests in 0.000s\n\nOK"))
                .view(ctx),
            ToolRow::new(Icon::Terminal, "Running", "npm run dev")
                .result(ToolResult::Running {
                    elapsed: Some("12 s".to_owned()),
                })
                .disclosure(false, msg())
                .view(ctx),
            ToolRow::new(
                Icon::Terminal,
                "Ran",
                "cargo test --workspace --all-features --all-targets -- --nocapture",
            )
            .result(ToolResult::Text {
                label: "1 failed".to_owned(),
                tone: Tone::Danger,
                icon: Some(Icon::CircleX),
            })
            .disclosure(false, msg())
            .view(ctx),
            ToolRow::new(Icon::Terminal, "Running", "cargo test")
                .result(ToolResult::Running { elapsed: None })
                .view(ctx),
            ToolRow::new(Icon::Search, "Searched", "fn discount")
                .disclosure(false, msg())
                .view(ctx),
        ],
    )
}

fn diffs<'a>(ctx: Ctx) -> Element<'a, Message> {
    let lines = edit();
    group(
        ctx,
        "Diff",
        [
            DiffView::new(&lines).numbered(12).view(ctx),
            DiffView::new(&lines).limit(3, msg()).view(ctx),
        ],
    )
}

fn approvals<'a>(ctx: Ctx) -> Element<'a, Message> {
    group(
        ctx,
        "Approval",
        [
            ApprovalCard::new(Icon::Terminal, "Let hn-code run this command?")
                .reason("To install the dependency before formatting prices.")
                .detail("pip install babel")
                .allow([
                    action("Allow once", ActionKind::Primary),
                    action("Allow for this session", ActionKind::Secondary),
                ])
                .deny(action("Don't allow", ActionKind::Secondary))
                .view(ctx),
            ApprovalCard::new(Icon::Pencil, "Let hn-code edit this file?")
                .detail("src/calc.py")
                .allow([Action::new(
                    "Allow once",
                    ActionKind::Primary,
                    ActionState::Pending,
                )])
                .note(ctx.label("Sending your answer…", Type::Small, ctx.pal.muted))
                .view(ctx),
        ],
    )
}

fn working<'a>(ctx: Ctx) -> Element<'a, Message> {
    let line = |wording: Wording, waiting| {
        crate::conversation::ending::working_line(ctx, &wording.headline, waiting)
    };
    group(
        ctx,
        "Working",
        [
            line(client_present::working(None, None, false), false),
            line(client_present::working(None, None, true), true),
            line(
                client_present::working(Some(client_state::view::TurnPhase::Stopping), None, false),
                false,
            ),
            line(
                client_present::working(
                    Some(client_state::view::TurnPhase::QueuedForModel),
                    Some(2),
                    false,
                ),
                false,
            ),
        ],
    )
}

fn chips<'a>(ctx: Ctx) -> Element<'a, Message> {
    let chip = |label: &str, icon, open| {
        Chip::new(label, ActionState::Enabled(msg()))
            .icon(icon)
            .menu(open)
            .view(ctx)
    };
    group(
        ctx,
        "Composer chips",
        [strip(
            ctx,
            [
                chip("qwen4-35b-a3b", Icon::Sparkles, false),
                chip("Do the work", Icon::Pencil, false),
                chip("Plan first", Icon::Pencil, true),
                Chip::new("Edits allowed", ActionState::Enabled(msg()))
                    .icon(Icon::Shield)
                    .tone(Tone::Warning)
                    .icon_only(true)
                    .view(ctx),
                Chip::new("Answer questions", ActionState::Pending)
                    .icon(Icon::Pencil)
                    .view(ctx),
            ],
        )],
    )
}
