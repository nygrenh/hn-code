//! The notification lane floats: it never moves layout and only its cards take input.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::TurnId;
use client_state::view::{Notification, NotifyKind};
use iced::widget::{container, mouse_area, stack};
use iced::{Event, Fill, Point, Size, mouse};

use crate::app::feedback::{AppTrouble, Hint, MasterTrouble};
use crate::app::{App, Event as Report, Message, Severity};
use crate::persist::UiState;
use crate::ui::toaster;

use super::harness::{Harness, context};

fn app() -> App {
    App::new(
        crate::demo::model().unwrap(),
        UiState::default(),
        true,
        None,
    )
}

fn click(harness: &mut Harness<'_>, point: Point) -> Vec<Message> {
    harness.send(
        &[
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ],
        mouse::Cursor::Available(point),
    )
}

/// The geometry of the shell chrome: dock and bar bounds.
fn chrome(app: &App, (width, height): (u16, u16)) -> Vec<String> {
    let mut harness = Harness::new(app.view(), width, height);
    let measure = harness.measure();
    let docks = measure.docks.iter().map(|d| format!("{:?}", d.bounds));
    let bars = measure.bars.iter().map(|(bounds, _)| format!("{bounds:?}"));
    docks.chain(bars).collect()
}

#[test]
fn cards_never_move_the_shell_layout() {
    let mut loaded = app();
    let master = loaded.model.masters[0].id;
    for event in [
        Report::App(AppTrouble::Task),
        Report::Master(master, MasterTrouble::Identity),
        Report::Hint(Hint::NeedQueueConnection),
        Report::Hint(Hint::QueueRequiresApp),
        Report::Hint(Hint::EmptyQueueMessage),
    ] {
        loaded.report(event);
    }
    let row = loaded.model.list.sessions[0].clone();
    loaded
        .feedback
        .set_window(crate::app::feedback::Window::Away);
    for n in 0..3u8 {
        loaded.report(Report::Attention(Notification {
            session: row.id,
            project: row.project,
            kind: NotifyKind::TurnFailed {
                turn: TurnId::from_bytes([n; 16]),
                class: client_state::view::FailureClass::ProviderTimeout,
            },
        }));
    }
    let mut one = app();
    one.report(Report::App(AppTrouble::Task));
    let empty = app();
    for size in [(1200, 800), (900, 600), (520, 480)] {
        let base = chrome(&empty, size);
        assert!(!base.is_empty());
        // The cards' own action bars are extra; every chrome rectangle stays put.
        for (name, app) in [("one", &one), ("many", &loaded)] {
            let shown = chrome(app, size);
            assert!(
                base.iter().all(|rect| shown.contains(rect)),
                "{name} cards at {size:?}: {shown:?} vs {base:?}"
            );
        }
    }
}

#[test]
fn only_cards_take_pointer_input() {
    let ctx = context(Size::new(600.0, 400.0), true, 1.0);
    let below = mouse_area(container("below").width(Fill).height(Fill)).on_press(Message::Noop);
    let card = mouse_area(container("card").width(Fill).height(200)).on_press(Message::SaveLayout);
    let lane = toaster(ctx, [card.into()], None).unwrap();
    let mut harness = Harness::new(stack![below, lane], 600, 400);
    let free = click(&mut harness, Point::new(20.0, 20.0));
    assert!(matches!(free.as_slice(), [Message::Noop]), "{free:?}");
    let on_card = click(&mut harness, Point::new(500.0, 300.0));
    assert!(
        matches!(on_card.as_slice(), [Message::SaveLayout]),
        "{on_card:?}"
    );
}

#[test]
fn copy_is_offered_only_on_cards_with_detail() {
    use client_present::Wording;

    let ctx = context(Size::new(600.0, 400.0), true, 1.0);
    let labels = |detail: Option<&str>| {
        let wording = Wording {
            headline: "Something happened".into(),
            detail: detail.map(|text| text.to_owned().into()),
            next: None,
        };
        let card = crate::ui::toast(ctx, Severity::Warning, &wording, []);
        let mut harness = Harness::new(card, 600, 400);
        harness
            .measure()
            .text()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert!(!labels(None).iter().any(|t| t == "Copy"));
    assert!(labels(Some("raw cause")).iter().any(|t| t == "Copy"));
}
