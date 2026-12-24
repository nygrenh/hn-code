//! The dialog with the opened folder or file.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::{
    ScratchFolder, ScratchShown, scratch_about, scratch_beside_plan, scratch_binary,
    scratch_closed, scratch_empty, scratch_empty_file, scratch_facts, scratch_failure,
    scratch_listed, scratch_name, scratch_reading, scratch_shown, scratch_title, visible_name,
};
use client_state::view::{ScratchContents, ScratchEntryView, ScratchKind};
use iced::Element;
use iced::widget::{column, row};

use crate::app::{Message, Severity};
use crate::icons::Icon;
use crate::theme::Type;
use crate::ui::{
    Action, ActionBar, ActionKind, ActionState, Ctx, FileRow, Line, MEDIUM, Modal, ModalSize,
    Problem, Spacing, Tip, Viewed, code_row, para, uniform_rows,
};

use super::{FileText, FilesMsg, FilesPage, MOST, held};

const SIZE: ModalSize = ModalSize::Large;
/// Takes the focus when another path opens.
pub(super) const REFRESH_ID: &str = "files-refresh";

/// Columns of code that fit in a row of the dialog.
pub(super) fn columns(l: Ctx) -> usize {
    code_row::columns(l, SIZE.body_width(l))
}

fn press(message: FilesMsg) -> ActionState {
    ActionState::Enabled(Message::Files(message))
}

pub(crate) fn view(l: Ctx, page: &FilesPage) -> Element<'_, Message> {
    let body = crate::app::layers::item_gate(body(l, page), format!("files:{}", page.opened));
    let more = page.has_more().then(|| {
        let state = if page.reading.is_some() {
            ActionState::Disabled(client_present::Wording::label(scratch_reading()))
        } else {
            press(FilesMsg::More)
        };
        Action::new("Show more", ActionKind::Secondary, state)
    });
    Modal::new(
        l,
        scratch_title(),
        SIZE,
        body,
        more,
        Some(Message::DismissLayer),
    )
    .pinned(head(l, page), extent(page), |viewport| {
        Message::Files(FilesMsg::Scrolled(Viewed {
            offset: viewport.absolute_offset().y,
            height: viewport.bounds().height,
        }))
    })
    .into()
}

/// Where the user is, how to leave, and what went wrong.
fn head<'a>(l: Ctx, page: &'a FilesPage) -> Element<'a, Message> {
    let path = page.open.path();
    let up = (!path.is_empty()).then(|| {
        Action::icon_only(
            Icon::ChevronLeft,
            Tip::new("Open the folder above"),
            ActionKind::Ghost,
            press(FilesMsg::Up),
        )
        .view(l)
    });
    let refresh = Action::new("Refresh", ActionKind::Ghost, press(FilesMsg::Refresh))
        .icon(Icon::Refresh)
        .id(REFRESH_ID);
    let place: Element<'a, Message> = if path.is_empty() {
        let about = para(l, scratch_about(), Type::Small, l.pal.muted);
        row![about.width(iced::Fill), refresh.view(l)]
            .align_y(iced::Center)
            .into()
    } else {
        let path = Line::new(l, visible_name(path)).font(MEDIUM);
        ActionBar::new(l, path, [refresh]).into()
    };
    let bar = row![up, place]
        .spacing(l.space(Spacing::Sm))
        .align_y(iced::Center);
    let note = (page.from_plan && !page.open.is_folder())
        .then(|| para(l, scratch_beside_plan(), Type::Small, l.pal.muted));
    let full = page
        .contents()
        .is_some_and(|contents| contents.is_cut() && held(contents) >= MOST);
    let full = full.then(|| {
        let text = "hn-code shows no more of a file here. Run \"hn-code sessions files\" to get all of it.";
        para(l, text, Type::Small, l.pal.muted)
    });
    column![bar, note, full, problem(l, page)]
        .spacing(l.space(Spacing::Sm))
        .into()
}

fn problem<'a>(l: Ctx, page: &FilesPage) -> Option<Element<'a, Message>> {
    let failure = page.failure.as_ref()?;
    let master = page.open.session().master();
    let wording = scratch_failure(failure, page.open.is_folder(), Some(master));
    let mut problem = Problem::new(Severity::Error, wording.headline).actions([Action::new(
        "Try again",
        ActionKind::Secondary,
        press(FilesMsg::Refresh),
    )]);
    let old = page
        .open
        .shown()
        .map(|_| "Below is what was read before.".into());
    let body = crate::errors::sentences(wording.detail.map(String::from).into_iter().chain(old));
    if !body.is_empty() {
        problem = problem.body(body);
    }
    Some(problem.view(l))
}

/// How much is shown, when that is not everything, or that a read is under way.
fn extent(page: &FilesPage) -> String {
    if page.reading.is_some() && page.open.shown().is_some() {
        return scratch_reading().to_owned();
    }
    match page.open.shown() {
        Some(ScratchShown::Folder(folder)) => scratch_listed(folder).unwrap_or_default(),
        Some(ScratchShown::File(contents))
            if page.text.as_ref().is_some_and(|t| !t.is_binary()) =>
        {
            scratch_shown(contents).unwrap_or_default()
        }
        _ => String::new(),
    }
}

fn body(l: Ctx, page: &FilesPage) -> Element<'_, Message> {
    let said = |text: String| para(l, text, Type::Body, l.pal.muted).into();
    match page.open.shown() {
        // The problem above says why nothing is here.
        None if page.failure.is_some() => said(String::new()),
        None => said(scratch_reading().to_owned()),
        Some(ScratchShown::Folder(folder)) => list(l, page, folder),
        Some(ScratchShown::File(contents)) => match page.text.as_deref() {
            None => said(scratch_reading().to_owned()),
            Some(text) if text.is_binary() => said(scratch_binary(contents.total_size())),
            Some(text) if text.len() == 0 => said(scratch_empty_file().to_owned()),
            Some(text) => lines(l, page.viewed, text),
        },
    }
}

fn lines(l: Ctx, viewed: Viewed, text: &FileText) -> Element<'_, Message> {
    uniform_rows(
        text.len(),
        code_row::height(l),
        shown(l, viewed),
        move |at| {
            crate::perf::count(|c| c.file_rows += 1);
            let (number, line) = text.row(at).unwrap_or_default();
            code_row::code_row(l, number, line)
        },
    )
}

/// Before the first scroll report, the dialog may be as high as the window.
fn shown(l: Ctx, viewed: Viewed) -> Viewed {
    if viewed.height > 0.0 {
        viewed
    } else {
        Viewed {
            height: SIZE.height(l),
            ..viewed
        }
    }
}

fn list<'a>(l: Ctx, page: &'a FilesPage, folder: &'a ScratchFolder) -> Element<'a, Message> {
    let entries = folder.entries();
    if entries.is_empty() {
        let empty = scratch_empty(page.open.path());
        return para(l, empty, Type::Body, l.pal.muted).into();
    }
    uniform_rows(
        entries.len(),
        FileRow::height(l),
        shown(l, page.viewed),
        move |at| {
            crate::perf::count(|c| c.file_rows += 1);
            entries.get(at).map_or_else(
                || iced::widget::Space::new().into(),
                |entry| entry_row(l, page.open.path(), entry),
            )
        },
    )
}

fn entry_row<'a>(l: Ctx, folder: &str, entry: &ScratchEntryView) -> Element<'a, Message> {
    let state = match (scratch_closed(entry), entry.name.path_in(folder)) {
        (None, Some(path)) => press(FilesMsg::Go(path, entry.kind)),
        (why, _) => ActionState::Disabled(client_present::Wording::label(
            why.unwrap_or("This name cannot be opened"),
        )),
    };
    FileRow {
        name: scratch_name(&entry.name).into_owned(),
        facts: scratch_facts(entry, |at| l.clock.when(at)),
        icon: match entry.kind {
            ScratchKind::Folder => Icon::Folder,
            ScratchKind::File => Icon::File,
            ScratchKind::Link | ScratchKind::Other | ScratchKind::Unknown(_) => Icon::Alert,
        },
        state,
    }
    .view(l)
}
