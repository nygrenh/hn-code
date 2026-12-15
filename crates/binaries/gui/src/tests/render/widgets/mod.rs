//! Input and geometry regressions for shared components.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use iced::advanced::widget::{Id, Operation, operation::Outcome};
use iced::keyboard::{self, Key, Location, Modifiers, key};
use iced::{Event, Length, Point, Size, mouse};

use crate::app::{
    App, Layer, Message,
    layers::{ChoiceMsg, gate},
};
use crate::model::Model;
use crate::persist::UiState;
use crate::ui::{
    Action, ActionBar, ActionKind, ActionState, BODY_ID, FOOTER_ID, Field, FieldState, HEADER_ID,
    Line, Modal, ModalSize, PANEL_ID, para,
};

use super::harness::{Harness, context, overlaps, within};

fn click(harness: &mut Harness<'_>, point: Point) -> Vec<Message> {
    harness.send(
        &[
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ],
        mouse::Cursor::Available(point),
    )
}

fn key(named: key::Named, physical: key::Code, modifiers: Modifiers) -> Event {
    Event::Keyboard(keyboard::Event::KeyPressed {
        key: Key::Named(named),
        modified_key: Key::Named(named),
        physical_key: key::Physical::Code(physical),
        location: Location::Standard,
        modifiers,
        text: None,
        repeat: false,
    })
}

#[test]
fn action_bar_overflow_uses_the_measured_entries_and_app_layer() {
    let ctx = context(Size::new(115.0, 100.0), true, 1.0);
    let list = [
        Action::new(
            "Pin",
            ActionKind::Primary,
            ActionState::Enabled(Message::Noop),
        ),
        Action::new(
            "Unavailable reservation with a long label",
            ActionKind::Secondary,
            ActionState::Disabled(Wording::label("A reason to wait")),
        ),
        Action::new(
            "Waiting to confirm",
            ActionKind::Secondary,
            ActionState::Pending,
        ),
        Action::new(
            "Show or hide the navigation sidebar",
            ActionKind::Ghost,
            ActionState::Enabled(Message::ToggleSidebar),
        ),
    ];
    let mut harness = Harness::new(
        ActionBar::new(
            ctx,
            Line::new(ctx, "This lead may shrink in narrow rows"),
            list,
        ),
        115,
        100,
    );
    let probe = harness.measure();
    let (bounds, bar) = probe.bars.first().expect("production ActionBar");
    assert_eq!(bar.actions.len(), 1);
    assert_eq!(bar.hidden, 3);
    assert!(
        bar.natural_actions
            .first()
            .is_some_and(|width| *width > 20.0)
    );
    let trigger = bar.trigger.expect("more actions");
    assert!(within(trigger, *bounds));
    assert!(!overlaps(trigger, bar.lead));
    let opened = click(&mut harness, trigger.center());
    let [Message::Choices(ChoiceMsg::Open(menu))] = opened.as_slice() else {
        panic!("one click must open the app-owned choices layer");
    };
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    let before = app.sidebar;
    drop(app.update(Message::Choices(ChoiceMsg::Open(menu.clone()))));
    let layer = app.layers.focus_key().expect("mounted choices layer");
    assert!(matches!(app.layers.top(), Some(Layer::Choices(_))));
    for index in [0, 1] {
        drop(app.update(Message::Choices(ChoiceMsg::Pick(layer, index))));
        assert_eq!(app.sidebar, before);
        assert!(app.layers.is_top_choice(layer));
    }
    drop(app.update(Message::Choices(ChoiceMsg::Pick(layer, 2))));
    assert_ne!(app.sidebar, before);
    assert!(app.layers.top().is_none());
}

#[test]
fn tooltip_is_only_present_when_the_line_truncates() {
    let source = "A title that is far too wide to fit in sixty pixels";
    for width in [65, 600] {
        let ctx = context(Size::new(f32::from(width), 160.0), true, 1.0);
        let mut harness = Harness::new(Line::new(ctx, source).width(Length::Fill), width, 160);
        let position = Point::new(10.0, 5.0);
        let cursor = mouse::Cursor::Available(position);
        drop(harness.send(
            &[Event::Mouse(mouse::Event::CursorMoved { position })],
            cursor,
        ));
        let _pixmap = harness.draw(ctx.pal, cursor);
        let probe = harness.measure();
        let visible = probe.text().next().expect("line text");
        if width == 65 {
            assert!(visible.ends_with('…'), "{visible}");
            assert!(
                probe.text().any(|text| text == source),
                "hover must expose the full source"
            );
        } else {
            assert_eq!(
                probe.text().collect::<Vec<_>>(),
                [source],
                "a fitting title must not create an overlay"
            );
        }
    }
}

#[test]
fn modal_scroll_keeps_chrome_fixed_and_focus_stays_in_the_active_frame() {
    let size = Size::new(360.0, 420.0);
    let ctx = context(size, true, 1.5);
    let field = |id: &'static str| {
        Field::new(
            ctx,
            "Name",
            "Name",
            "",
            FieldState::Editable(Box::new(Message::SearchChanged)),
        )
        .id(id)
    };
    let body = iced::widget::column![
        field("first"),
        para(
            ctx,
            "Long detail\n".repeat(90),
            crate::theme::Type::Body,
            ctx.pal.text
        ),
        field("last")
    ];
    let actions = [Action::new(
        "Apply",
        ActionKind::Primary,
        ActionState::Enabled(Message::ResetLayout),
    )
    .id("apply")];
    let modal = Modal::new(
        ctx,
        "A tall modal with a heading that may not fit",
        ModalSize::Large,
        body,
        actions,
        None,
    );
    let parent = gate(field("parent").into(), false);
    let mut harness = Harness::new(
        iced::widget::stack![parent, modal]
            .width(Length::Fill)
            .height(Length::Fill),
        360,
        420,
    );
    let before = harness.measure();
    let header = before.containers[&Id::new(HEADER_ID)];
    let footer = before.containers[&Id::new(FOOTER_ID)];
    let panel = before.containers[&Id::new(PANEL_ID)];
    let (body, initial) = before.scrolling[&Id::new(BODY_ID)];
    assert!(within(panel, iced::Rectangle::with_size(size)));
    assert!(within(body, panel));
    assert!(!overlaps(body, header) && !overlaps(body, footer));
    drop(harness.send(
        &[Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -175.0 },
        })],
        mouse::Cursor::Available(body.center()),
    ));
    let after = harness.measure();
    assert!(
        after.scrolling[&Id::new(BODY_ID)].1.y > initial.y,
        "panel {panel:?}, body {body:?}, scroll {initial:?} -> {:?}",
        after.scrolling[&Id::new(BODY_ID)]
    );
    assert_eq!(after.containers[&Id::new(HEADER_ID)], header);
    assert_eq!(after.containers[&Id::new(FOOTER_ID)], footer);

    for id in ["first", "last", "apply", "first"] {
        move_focus(&mut harness, true);
        let measure = harness.measure();
        assert_eq!(measure.focused, [Id::new(id)]);
        if id == "last" {
            assert!(
                measure.scrolling[&Id::new(BODY_ID)].1.y > after.scrolling[&Id::new(BODY_ID)].1.y
            );
        }
    }
    operate_focus(
        &mut harness,
        Box::new(crate::ui::focus_control_operation(Id::new("last"))),
    );
    let named_focus = harness.measure();
    assert_eq!(named_focus.focused, [Id::new("last")]);
    assert!(named_focus.scrolling[&Id::new(BODY_ID)].1.y > after.scrolling[&Id::new(BODY_ID)].1.y);
    move_focus(&mut harness, false);
    let unfocused = harness.draw(ctx.pal, mouse::Cursor::Unavailable);
    move_focus(&mut harness, false);
    assert_eq!(harness.measure().focused, [Id::new("apply")]);
    let focused = harness.draw(ctx.pal, mouse::Cursor::Unavailable);
    assert!(focus_ring_pixels(&unfocused, &focused, footer) >= 10);
    for (named, physical) in [
        (key::Named::Enter, key::Code::Enter),
        (key::Named::Space, key::Code::Space),
    ] {
        assert!(matches!(
            harness
                .send(
                    &[key(named, physical, Modifiers::empty())],
                    mouse::Cursor::Unavailable
                )
                .as_slice(),
            [Message::ResetLayout]
        ));
    }
}

fn move_focus(harness: &mut Harness<'_>, forward: bool) {
    // The ring follows keyboard input, so the traversal starts with the key.
    drop(harness.send(
        &[key(key::Named::Tab, key::Code::Tab, Modifiers::empty())],
        mouse::Cursor::Unavailable,
    ));
    operate_focus(harness, Box::new(crate::ui::focus_operation(forward)));
}

#[test]
fn a_short_modal_hugs_its_content_and_a_tall_one_stays_inside_the_window() {
    let size = Size::new(1000.0, 900.0);
    let ctx = context(size, true, 1.0);
    let short = |ctx| {
        Modal::new(
            ctx,
            "Short",
            ModalSize::Large,
            para(ctx, "One line", crate::theme::Type::Body, ctx.pal.text),
            [Action::new(
                "Done",
                ActionKind::Primary,
                ActionState::Enabled(Message::ResetLayout),
            )],
            None,
        )
    };
    let mut harness = Harness::new(short(ctx), 1000, 900);
    let panel = harness.measure().containers[&Id::new(PANEL_ID)];
    assert!(panel.height < 250.0, "a one-line modal is {panel:?}");

    let squeezed = context(Size::new(1000.0, 300.0), true, 1.0);
    let tall = Modal::new(
        squeezed,
        "Tall",
        ModalSize::Large,
        para(
            squeezed,
            "Line\n".repeat(80),
            crate::theme::Type::Body,
            squeezed.pal.text,
        ),
        [Action::new(
            "Done",
            ActionKind::Primary,
            ActionState::Enabled(Message::ResetLayout),
        )],
        None,
    );
    let mut harness = Harness::new(tall, 1000, 300);
    let measure = harness.measure();
    let window = iced::Rectangle::with_size(Size::new(1000.0, 300.0));
    assert!(within(measure.containers[&Id::new(FOOTER_ID)], window));
}

#[test]
fn a_disabled_primary_keeps_a_dimmed_fill() {
    let ctx = context(Size::new(240.0, 80.0), true, 1.0);
    let render = |state| {
        let mut harness = Harness::new(
            iced::widget::container(
                Action::new("Save", ActionKind::Primary, state)
                    .width(Length::Fill)
                    .view(ctx),
            )
            .padding(20.0),
            240,
            80,
        );
        harness.draw(ctx.pal, mouse::Cursor::Unavailable)
    };
    let pixel = |pixmap: &tiny_skia::Pixmap| {
        let at = pixmap.pixel(30, 40).expect("inside");
        [at.red(), at.green(), at.blue()]
    };
    let enabled = pixel(&render(ActionState::Enabled(Message::ResetLayout)));
    let disabled = pixel(&render(ActionState::Disabled(Wording::label("Not yet"))));
    let page = [0x13, 0x13, 0x16];
    assert_ne!(disabled, page, "a disabled primary still has a fill");
    assert_ne!(disabled, enabled, "and the fill is dimmed");
}

#[test]
fn a_click_focuses_without_a_ring_and_a_key_brings_it_back() {
    let ctx = context(Size::new(360.0, 200.0), true, 1.0);
    let button = || {
        Action::new(
            "Apply",
            ActionKind::Secondary,
            ActionState::Enabled(Message::ResetLayout),
        )
        .id("apply")
    };
    let mut harness = Harness::new(
        iced::widget::container(button().view(ctx)).padding(20.0),
        360,
        200,
    );
    let idle = harness.draw(ctx.pal, mouse::Cursor::Unavailable);
    let centre = iced::Point::new(60.0, 40.0);
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    drop(harness.send(&[press], mouse::Cursor::Available(centre)));
    assert_eq!(harness.measure().focused, [Id::new("apply")]);
    let clicked = harness.draw(ctx.pal, mouse::Cursor::Unavailable);
    let area = iced::Rectangle::with_size(Size::new(360.0, 200.0));
    assert_eq!(focus_ring_pixels(&idle, &clicked, area), 0);
    drop(harness.send(
        &[key(key::Named::Tab, key::Code::Tab, Modifiers::empty())],
        mouse::Cursor::Unavailable,
    ));
    let keyed = harness.draw(ctx.pal, mouse::Cursor::Unavailable);
    assert!(focus_ring_pixels(&idle, &keyed, area) >= 10);
}

fn operate_focus(harness: &mut Harness<'_>, mut operation: Box<dyn Operation>) {
    loop {
        harness.ui.operate(&harness.renderer, operation.as_mut());
        let Outcome::Chain(next) = operation.finish() else {
            break;
        };
        operation = next;
    }
}

fn focus_ring_pixels(
    before: &tiny_skia::Pixmap,
    after: &tiny_skia::Pixmap,
    bounds: iced::Rectangle,
) -> usize {
    let width = before.width();
    (0..before.height())
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .filter(|(x, y)| {
            bounds.contains(Point::new(*x as f32, *y as f32))
                && before.pixel(*x, *y) != after.pixel(*x, *y)
        })
        .count()
}

#[test]
fn replacing_an_action_cancels_the_old_press_and_focus() {
    use crate::dock::Pane;
    let ctx = context(Size::new(220.0, 100.0), false, 1.0);
    let button = |pane, id| {
        Action::new(
            "Show pane",
            ActionKind::Secondary,
            ActionState::Enabled(Message::FocusPane(pane)),
        )
        .id(id)
        .view(ctx)
    };
    let mut harness = Harness::new(button(Pane::Queue, "show-queue"), 220, 100);
    let cursor = mouse::Cursor::Available(Point::new(10.0, 10.0));
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    assert!(harness.send(&[press], cursor).is_empty());
    assert_eq!(harness.measure().focused, [Id::new("show-queue")]);

    let mut harness = harness.rebuild(button(Pane::Activity, "show-activity"));
    assert!(harness.send(&[release], cursor).is_empty());
    assert!(harness.measure().focused.is_empty());
    let enter = key(key::Named::Enter, key::Code::Enter, Modifiers::empty());
    assert!(harness.send(&[enter], cursor).is_empty());
    assert!(matches!(
        click(&mut harness, Point::new(10.0, 10.0)).as_slice(),
        [Message::FocusPane(Pane::Activity)]
    ));
}

#[test]
fn reordering_approval_actions_cannot_retarget_a_pressed_control() {
    use crate::approvals::ApprovalMsg;
    use client_state::re_exports::{ApprovalId, MasterId, SessionId};
    use client_state::view::Q;
    let ctx = context(Size::new(280.0, 100.0), true, 1.0);
    let session = Q::new(
        MasterId::from_bytes([1; 32]),
        SessionId::from_bytes([2; 16]),
    );
    let action = |byte: u8| {
        let target = ApprovalId::from_bytes([byte; 16]);
        Action::new(
            "Approve",
            ActionKind::Primary,
            ActionState::Enabled(Message::Approval(ApprovalMsg::Approve((session, target)))),
        )
        .id(format!("approve-{target}"))
    };
    let bar = |first, second| {
        ActionBar::new(
            ctx,
            Line::new(ctx, "Actions"),
            [action(first), action(second)],
        )
    };
    let mut harness = Harness::new(bar(1, 2), 280, 100);
    let probe = harness.measure();
    let (_, measured) = probe.bars.first().expect("approval action bar");
    let point = measured.actions.first().expect("first approval").center();
    let cursor = mouse::Cursor::Available(point);
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    assert!(
        harness
            .send(std::slice::from_ref(&press), cursor)
            .is_empty()
    );

    let mut harness = harness.rebuild(bar(2, 1));
    assert!(
        harness
            .send(std::slice::from_ref(&release), cursor)
            .is_empty()
    );
    assert!(harness.measure().focused.is_empty());
    assert!(
        harness
            .send(
                &[key(key::Named::Enter, key::Code::Enter, Modifiers::empty())],
                cursor
            )
            .is_empty()
    );

    assert!(harness.send(&[press], cursor).is_empty());
    let mut harness = harness.rebuild(bar(2, 1));
    let sent = harness.send(&[release], cursor);
    assert!(
        matches!(sent.as_slice(), [Message::Approval(ApprovalMsg::Approve((_, chosen)))] if *chosen == ApprovalId::from_bytes([2; 16]))
    );
}

#[test]
fn editor_only_submits_the_configured_gesture_while_editable() {
    use crate::ui::{Editor, EditorState, Submit};
    use iced::widget::text_editor;

    let ctx = context(Size::new(280.0, 100.0), true, 1.0);
    let content = text_editor::Content::with_text("A message");
    let edit = Editor::new(
        ctx,
        &content,
        EditorState::Editable(Box::new(Message::Edit)),
    )
    .id("editor")
    .submit(Submit::CtrlEnter, Message::ResetLayout);
    let mut harness = Harness::new(edit, 280, 100);
    let unavailable = mouse::Cursor::Unavailable;
    let enter = |modifiers| key(key::Named::Enter, key::Code::Enter, modifiers);
    assert!(
        harness
            .send(&[enter(Modifiers::CTRL)], unavailable)
            .is_empty()
    );
    move_focus(&mut harness, true);
    assert!(matches!(
        harness
            .send(&[enter(Modifiers::empty())], unavailable)
            .as_slice(),
        [Message::Edit(text_editor::Action::Edit(
            text_editor::Edit::Enter
        ))]
    ));
    assert!(matches!(
        harness
            .send(&[enter(Modifiers::CTRL)], unavailable)
            .as_slice(),
        [Message::ResetLayout]
    ));

    let held = Editor::new(
        ctx,
        &content,
        EditorState::Disabled(Wording::label("Loading")),
    )
    .id("editor")
    .submit(Submit::CtrlEnter, Message::ResetLayout);
    let mut harness = harness.rebuild(held);
    assert!(
        harness
            .send(&[enter(Modifiers::CTRL)], unavailable)
            .is_empty()
    );
}

#[test]
fn editor_leaves_global_shortcuts_for_the_shell() {
    use crate::ui::{Editor, EditorState};
    use iced::{advanced::clipboard, event::Status, widget::text_editor};

    let viewport = Size::new(360.0, 260.0);
    let ctx = context(viewport, false, 1.0);
    let content = text_editor::Content::with_text("A message");
    let edit = Editor::new(
        ctx,
        &content,
        EditorState::Editable(Box::new(Message::Edit)),
    )
    .id("editor");
    let mut harness = Harness::new(edit, 360, 260);
    move_focus(&mut harness, true);
    assert_eq!(harness.measure().focused, [Id::new("editor")]);

    let pressed = |character: &'static str, physical, modifiers| keyboard::Event::KeyPressed {
        key: Key::Character(character.into()),
        modified_key: Key::Character(character.into()),
        physical_key: key::Physical::Code(physical),
        location: Location::Standard,
        modifiers,
        text: Some(character.into()),
        repeat: false,
    };
    let settings = pressed(",", key::Code::Comma, Modifiers::COMMAND);
    let stop = pressed(".", key::Code::Period, Modifiers::COMMAND);
    let mut messages = Vec::new();
    let (_, statuses) = harness.ui.update(
        &[Event::Keyboard(settings.clone()), Event::Keyboard(stop)],
        mouse::Cursor::Unavailable,
        &mut harness.renderer,
        &mut clipboard::Null,
        &mut messages,
    );
    assert_eq!(statuses, [Status::Ignored, Status::Ignored]);
    assert!(messages.is_empty());

    let mut app = App::new(Model::default(), UiState::default(), false, None);
    drop(app.update(Message::Key(settings, statuses[0])));
    assert!(matches!(app.layers.top(), Some(Layer::Settings(_))));

    assert!(matches!(
        harness
            .send(
                &[
                    Event::Keyboard(pressed(",", key::Code::Comma, Modifiers::empty())),
                    Event::Keyboard(pressed("a", key::Code::KeyA, Modifiers::COMMAND)),
                ],
                mouse::Cursor::Unavailable,
            )
            .as_slice(),
        [
            Message::Edit(text_editor::Action::Edit(text_editor::Edit::Insert(','))),
            Message::Edit(text_editor::Action::SelectAll),
        ]
    ));
}

#[test]
fn failed_refresh_keeps_the_cached_content_and_dispatches_retry() {
    use crate::ui::EmptyState;
    use client_state::view::{Fetch, IntentFailure, Remote, RemoteSource};

    let ctx = context(Size::new(360.0, 260.0), false, 1.0);
    let remote = Remote {
        value: Some("Cached results"),
        fetch: Fetch::Failed(IntentFailure::Timeout),
        source: RemoteSource::Cache,
    };
    let content = remote
        .value
        .map(|value| para(ctx, value, crate::theme::Type::Body, ctx.pal.text).into());
    let state = EmptyState::of(
        &remote,
        Wording::label("No data"),
        Message::Connection(crate::connection::ConnMsg::Refresh),
    );
    let mut harness = Harness::new(state.view(ctx, content), 360, 260);
    let measure = harness.measure();
    assert!(measure.text().any(|text| text == "Cached results"));
    assert!(
        measure
            .text()
            .any(|text| text.contains("Could not refresh data"))
    );
    let (_, bar) = measure.bars.first().expect("retry action bar");
    let retry = bar.actions.first().expect("retry action");
    assert!(matches!(
        click(&mut harness, retry.center()).as_slice(),
        [Message::Connection(crate::connection::ConnMsg::Refresh)]
    ));
}

#[test]
fn an_overflow_trigger_loses_press_and_focus_when_its_menu_is_replaced() {
    let ctx = context(Size::new(280.0, 100.0), true, 1.0);
    let bar = |width: f32, target: &'static str| {
        let hidden = Action::new(
            "A second action with a title that cannot fit next to the first",
            ActionKind::Secondary,
            ActionState::Enabled(Message::ToggleSidebar),
        )
        .id(target);
        iced::widget::container(ActionBar::new(
            ctx,
            Line::new(ctx, "Actions"),
            [
                Action::new(
                    "Pin",
                    ActionKind::Primary,
                    ActionState::Enabled(Message::Noop),
                ),
                hidden,
            ],
        ))
        .max_width(width)
    };
    let mut harness = Harness::new(bar(105.0, "sidebar-a"), 850, 100);
    let point = harness
        .measure()
        .bars
        .first()
        .expect("action bar")
        .1
        .trigger
        .expect("overflow")
        .center();
    let cursor = mouse::Cursor::Available(point);
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    let enter = key(key::Named::Enter, key::Code::Enter, Modifiers::empty());
    assert!(
        harness
            .send(std::slice::from_ref(&press), cursor)
            .is_empty()
    );

    let mut harness = harness.rebuild(bar(105.0, "sidebar-b"));
    assert!(
        harness
            .send(std::slice::from_ref(&release), cursor)
            .is_empty()
    );
    assert!(
        harness
            .send(std::slice::from_ref(&enter), cursor)
            .is_empty()
    );
    assert!(harness.send(&[press], cursor).is_empty());

    let mut harness = harness.rebuild(bar(1000.0, "sidebar-b"));
    assert!(
        harness
            .measure()
            .bars
            .first()
            .expect("action bar")
            .1
            .trigger
            .is_none()
    );
    let mut harness = harness.rebuild(bar(105.0, "sidebar-b"));
    assert!(harness.send(&[release, enter], cursor).is_empty());
}

#[test]
fn wordmarks_fit_the_top_bar_in_both_themes_and_widths() {
    use crate::ui::Wordmark;
    let output = std::env::var_os("HN_CODE_RENDER_PNG_DIR").map(std::path::PathBuf::from);
    let mut renderer = super::harness::software_renderer();
    for (width, scale) in [(360_u16, 1.5), (900, 1.0)] {
        for dark in [false, true] {
            let ctx = context(Size::new(f32::from(width), 40.0), dark, scale);
            let marks = [Wordmark::Hyphen, Wordmark::Dot, Wordmark::Tile].map(|mark| {
                iced::widget::container(mark.view(ctx))
                    .padding(8)
                    .center_y(40)
            });
            let strip =
                iced::widget::column(marks.map(iced::Element::<Message>::from)).width(Length::Fill);
            let mut harness = Harness::with_renderer(strip, width, 120, renderer);
            let bounds = iced::Rectangle::with_size(Size::new(f32::from(width), 120.0));
            let probe = harness.measure();
            assert!(
                probe
                    .text_regions(bounds, None)
                    .all(|(b, _)| within(b, bounds))
            );
            let pixmap = harness.draw(ctx.pal, mouse::Cursor::Unavailable);
            if let Some(directory) = &output {
                let theme = if dark { "dark" } else { "light" };
                super::harness::write_png(&pixmap, directory, &format!("wordmark-{width}-{theme}"));
            }
            renderer = harness.into_renderer();
        }
    }
}
