//! Choices, popovers, notices, the folder browser and pane headers.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use client_state::view::{Fetch, Remote, RemoteSource};
use iced::widget::{column, container};
use iced::{Element, Fill};

use crate::app::{Message, Severity};
use crate::icons::Icon;
use crate::theme::Extent;
use crate::ui::{
    Action, ActionKind, ActionState, Callout, Chip, ChoiceRow, Ctx, EmptyState, FileRow,
    FolderBrowser, FolderEntry, FolderListing, Line, Mark, Menu, PaneHeader, Popover, Problem,
    Side, Spacing, Tip, Tone, code_row, dismiss_action, notice, toast,
};

use super::group;

fn on() -> ActionState {
    ActionState::Enabled(Message::Noop)
}

fn action(label: &str, kind: ActionKind) -> Action {
    Action::new(label, kind, on())
}

pub(super) fn view<'a>(ctx: Ctx) -> Element<'a, Message> {
    column![
        choices(ctx),
        popovers(ctx),
        callouts(ctx),
        problems(ctx),
        lane(ctx),
        folders(ctx),
        files(ctx),
        headers(ctx),
    ]
    .spacing(ctx.space(Spacing::Xxl))
    .into()
}

fn modes(picked: usize) -> Vec<ChoiceRow> {
    [
        ("Do the work", "Edits files and runs commands"),
        ("Plan first", "Reads and proposes; changes nothing"),
        ("Just answer", "Reads and explains; changes nothing"),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (title, detail))| ChoiceRow::new(title, Mark::Tick(i == picked), on()).detail(detail))
    .collect()
}

fn permissions() -> [ChoiceRow; 4] {
    [
        ChoiceRow::new("Read files", Mark::Locked, on()).detail("Always"),
        ChoiceRow::new("Edit files", Mark::Box(true), on()).detail("In this project"),
        ChoiceRow::new("Run commands", Mark::Box(false), on()).detail("Asks first"),
        ChoiceRow::new(
            "Web requests",
            Mark::Box(false),
            ActionState::Disabled(Wording::label("No web tool yet")),
        )
        .detail("Off"),
    ]
}

fn choices<'a>(ctx: Ctx) -> Element<'a, Message> {
    group(
        ctx,
        "Choice rows",
        modes(0).into_iter().map(|row| row.view(ctx)),
    )
}

fn popovers<'a>(ctx: Ctx) -> Element<'a, Message> {
    let open = Popover::new(
        ctx,
        Chip::new("Do the work", on())
            .icon(Icon::Pencil)
            .menu(true)
            .view(ctx),
        Some(Menu::new(Extent::Menu, modes(0)).view(ctx)),
        Message::Noop,
    )
    .side(Side::Below);
    let closed = Popover::new(
        ctx,
        Chip::new("Closed popover", on()).menu(false).view(ctx),
        None,
        Message::Noop,
    );
    let permissions = Menu::new(Extent::Popover, permissions())
        .title("Allowed without asking")
        .footer(
            column![
                action("Rules for specific commands and paths", ActionKind::Ghost).view(ctx),
                crate::ui::ActionBar::new(
                    ctx,
                    Line::new(ctx, ""),
                    [
                        action("Save as default", ActionKind::Secondary),
                        action("Use for this session", ActionKind::Primary),
                    ],
                ),
            ]
            .spacing(ctx.space(Spacing::Sm)),
        )
        .view(ctx);
    // Room below the open popover, which floats over what follows.
    let room = container(Element::from(open))
        .height(ctx.extent(Extent::Menu))
        .width(Fill);
    group(
        ctx,
        "Menu and popover",
        [permissions, closed.into(), room.into()],
    )
}

fn callouts<'a>(ctx: Ctx) -> Element<'a, Message> {
    group(
        ctx,
        "Callout",
        [
            Callout::new(
                Tone::Warning,
                "hn-code will edit files and run commands without asking",
            )
            .body("Commands are not sandboxed: they can change anything you can.")
            .icon(Icon::Shield)
            .actions([action("Change this", ActionKind::Ghost)])
            .view(ctx),
            Callout::new(Tone::Info, "Two sessions can edit this project")
                .icon(Icon::Info)
                .view(ctx),
            Callout::new(Tone::Success, "Connected. Using qwen4-35b-a3b.")
                .icon(Icon::Check)
                .view(ctx),
            Callout::new(Tone::Danger, "That key was not accepted")
                .body("Check that you copied the whole key.")
                .view(ctx),
            Callout::new(Tone::Neutral, "Nothing needs your attention").view(ctx),
        ],
    )
}

fn problems<'a>(ctx: Ctx) -> Element<'a, Message> {
    let failed = Remote::<()> {
        value: None,
        fetch: Fetch::Failed(client_state::view::IntentFailure::Timeout),
        source: RemoteSource::Live,
    };
    group(
        ctx,
        "Problems",
        [
            Problem::new(Severity::Info, "hn-code needs a restart")
                .body("It was updated. Your sessions are kept.")
                .actions([action("Restart now", ActionKind::Secondary)])
                .view(ctx),
            Problem::new(Severity::Warning, "Another session is editing this project")
                .body("Two sessions can overwrite each other.")
                .actions([
                    action("Open that session", ActionKind::Primary),
                    action("Continue anyway", ActionKind::Secondary),
                ])
                .view(ctx),
            Problem::new(Severity::Error, "The model stopped answering")
                .body("Your message is kept. Start the server, then send it again.")
                .details(
                    "http://localhost:8080: connection refused",
                    true,
                    Message::Noop,
                )
                .actions([action("Send again", ActionKind::Secondary)])
                .view(ctx),
            Problem::new(Severity::Warning, "No model server found")
                .body("Start your local server and it appears here. You can also use an online service.")
                .actions([action("Choose a service", ActionKind::Secondary)])
                .view(ctx),
            Problem::new(Severity::Error, "This model cannot use tools")
                .body("It can answer questions but not edit files or run commands.")
                .actions([
                    action("Choose another model", ActionKind::Primary),
                    action("Just answer", ActionKind::Secondary),
                ])
                .view(ctx),
            notice(
                ctx,
                Severity::Warning,
                &Wording::label("A notice").with_detail("With its explanation"),
                [],
            ),
            toast(ctx, Severity::Info, &Wording::label("A toast"), []),
            EmptyState::of(&failed, Wording::label("No projects"), Message::Noop).view(ctx, None),
        ],
    )
}

/// Every kind of card in the lane, at lane width.
fn lane<'a>(ctx: Ctx) -> Element<'a, Message> {
    let card = |severity, wording: Wording, follow_up: Option<&str>| {
        let actions = follow_up
            .map(|label| action(label, ActionKind::Secondary))
            .into_iter()
            .chain([dismiss_action(Message::Noop)]);
        toast(ctx, severity, &wording, actions)
    };
    let cards = column![
        card(
            Severity::Info,
            Wording::label("Session archived"),
            Some("Undo")
        ),
        card(
            Severity::Info,
            Wording::label("Parser refactor is waiting for you"),
            Some("Open"),
        ),
        card(
            Severity::Error,
            Wording::label("Parser refactor failed").with_detail("The model stopped answering"),
            Some("Open"),
        ),
        card(
            Severity::Warning,
            Wording::label("Approval needed: Parser refactor"),
            Some("Open"),
        ),
        card(
            Severity::Warning,
            Wording::label("Approval needed: Parser refactor ×3"),
            Some("Open"),
        ),
        card(
            Severity::Error,
            Wording::label("Could not save your changes").with_detail("disk full"),
            None,
        ),
        Action::new("+2 more", ActionKind::Secondary, on()).view(ctx),
    ]
    .spacing(ctx.space(Spacing::Xs))
    .width(ctx.extent(Extent::Toast));
    group(ctx, "Notification lane", [cards.into()])
}

fn files<'a>(ctx: Ctx) -> Element<'a, Message> {
    let row = |name: &str, facts: &str, icon, state| {
        let row = FileRow {
            name: name.into(),
            facts: facts.into(),
            icon,
            state,
        };
        container(row.view(ctx)).height(FileRow::height(ctx)).into()
    };
    let closed = ActionState::Disabled(Wording::label("This name cannot be opened"));
    let line = |number: &str, text: &str| code_row::code_row(ctx, number.into(), text.into());
    group(
        ctx,
        "File rows and lines",
        [
            row("notes", "folder, 3 minutes ago", Icon::Folder, on()),
            row("chart.png", "87.9 KiB, 1 hour ago", Icon::File, on()),
            row(
                "caf\u{fffd}.txt",
                "This name cannot be opened",
                Icon::File,
                closed,
            ),
            line("1  ", "import csv"),
            line("   ", "a long line goes on without a number"),
        ],
    )
}

fn folders<'a>(ctx: Ctx) -> Element<'a, Message> {
    let entry = |name: &str, meta: &str, selected| FolderEntry {
        name: name.to_owned(),
        meta: meta.to_owned(),
        selected,
        press: Message::Noop,
    };
    let browser = |listing| {
        FolderBrowser::new("~/Code/test/", |_| Message::Noop, listing)
            .up(Message::Noop)
            .view(ctx)
    };
    group(
        ctx,
        "Folder browser",
        [
            browser(FolderListing::Entries(vec![
                entry("my-video", "main, 7 uncommitted changes", false),
                entry("study-calc", "Git, main", true),
                entry("notes", "Needs Git, set up when opened", false),
            ])),
            browser(FolderListing::Loading),
            browser(FolderListing::Failed(Wording::label(
                "You cannot read that folder",
            ))),
            browser(FolderListing::Entries(Vec::new())),
        ],
    )
}

fn headers<'a>(ctx: Ctx) -> Element<'a, Message> {
    let tool = |icon, tip| Action::icon_only(icon, Tip::new(tip), ActionKind::Ghost, on());
    group(
        ctx,
        "Pane header",
        [
            PaneHeader::new("Fix percentage discount")
                .subtitle("~/Code/test/study-calc")
                .actions([tool(Icon::Search, "Search"), tool(Icon::List, "Queue")])
                .view(ctx),
            PaneHeader::new("Queue")
                .actions([tool(Icon::Maximize, "Maximize"), tool(Icon::X, "Close")])
                .view(ctx),
        ],
    )
}
