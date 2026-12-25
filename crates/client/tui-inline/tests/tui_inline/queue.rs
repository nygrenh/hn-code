//! The queue panel and the conflict prompt as a terminal shows them.
use client_state::re_exports::{ItemId, Timestamp};
use client_state::view::IntentId;
use client_state::view::{
    Actor, Delivery, ItemKind, ItemState, LaneKind, OutboxPersistence, OutboxState,
    ProvisionalItem, Q, QueueEntry, QueueItemRow, QueueLane, QueueMove, QueueView, SyncState,
    WorkItemView,
};
use hn_code_tui_inline::{ChoicePrompt, ComposerKey, QueueAction, QueuePanel};

use crate::common::{Vt, master, session_id, terminal};

fn item_id(n: u8) -> ItemId {
    ItemId::from_bytes([n; 16])
}

fn item(n: u8, preview: &str, state: ItemState, delivery: Option<Delivery>) -> QueueEntry {
    let at = Timestamp::from_unix_millis(1_700_000_000_000).unwrap();
    QueueEntry::Item(Box::new(QueueItemRow {
        item: WorkItemView {
            id: Q::new(master(), item_id(n)),
            lane: LaneKind::Turn,
            lane_key: None,
            kind: ItemKind::Turn,
            position: u32::from(n),
            state,
            failure_class: None,
            effects: None,
            outcome_message: None,
            ended_by: None,
            revision: u32::from(n) + 10,
            delivery,
            overrides: None,
            preview: preview.to_owned(),
            turn: None,
            retry_of: None,
            submitted_by: Actor::Master,
            submitted_at: at,
            last_edited_by: None,
            updated_at: at,
        },
        pending: Vec::new(),
        conflicts: Vec::new(),
    }))
}

fn queue(entries: Vec<QueueEntry>) -> QueueView {
    QueueView {
        session: session_id(1),
        loaded: true,
        sync: SyncState::Live,
        change_seq: 3,
        lanes: vec![QueueLane {
            kind: LaneKind::Turn,
            key: None,
            entries,
        }],
    }
}

fn three() -> QueueView {
    queue(vec![
        item(
            1,
            "running now",
            ItemState::Running,
            Some(Delivery::NextTurn),
        ),
        item(
            2,
            "first queued",
            ItemState::Queued,
            Some(Delivery::NextTurn),
        ),
        item(3, "steer me", ItemState::Queued, Some(Delivery::Steer)),
        item(
            4,
            "long done",
            ItemState::Succeeded,
            Some(Delivery::NextTurn),
        ),
    ])
}

fn panel(view: &QueueView) -> QueuePanel {
    let mut panel = QueuePanel::new();
    panel.update(view);
    panel.set_focused(true);
    panel
}

#[test]
fn the_queue_panel_shows_live_items_with_the_steer_flag_above_the_status_line() {
    let vt = Vt::new(16, 70);
    let mut ui = terminal(&vt);
    ui.live_mut().set_status(Some("idle".to_owned()));
    ui.set_queue(Some(panel(&three())));
    ui.draw(None).unwrap();
    let screen = vt.screen();
    let at = |line: &str| {
        screen
            .iter()
            .position(|row| row.trim_end() == line)
            .unwrap_or_else(|| panic!("{line:?} missing from {screen:#?}"))
    };
    let title = at("queue: ↑↓ select   K/J move   s change delivery   c cancel   Esc done");
    let lane = at("Messages");
    let running = at("   1. running now  (running)");
    let first = at("›  2. first queued");
    let steer = at("   3. steer me  [during the current response]");
    assert!(title < lane && lane < running && running < first && first < steer);
    assert!(steer < at("idle"), "{screen:#?}");
    assert!(
        !screen.iter().any(|row| row.contains("long done")),
        "terminal items are left out: {screen:#?}"
    );
}

#[test]
fn an_unfocused_queue_panel_marks_no_selection_and_names_its_key() {
    let mut panel = panel(&three());
    panel.set_focused(false);
    let rows: Vec<String> = panel
        .layout(60, 10)
        .iter()
        .map(|row| row.text().trim_end().to_owned())
        .collect();
    assert_eq!(rows[0], "queue: Ctrl-O edit");
    assert!(rows.iter().all(|row| !row.starts_with('›')), "{rows:#?}");
}

#[test]
fn an_empty_queue_panel_takes_no_rows() {
    let vt = Vt::new(8, 40);
    let mut ui = terminal(&vt);
    ui.live_mut().set_status(Some("idle".to_owned()));
    ui.set_queue(Some(panel(&queue(Vec::new()))));
    ui.draw(None).unwrap();
    assert_eq!(&vt.screen()[..2], ["idle", "›"]);
}

#[test]
fn queue_keys_select_only_queued_items_and_carry_the_shown_revision() {
    let mut panel = panel(&three());
    assert_eq!(
        panel.selected(),
        Some(item_id(2)),
        "the running item is not selectable"
    );
    assert_eq!(panel.apply(&ComposerKey::Up), QueueAction::Edited);
    assert_eq!(panel.selected(), Some(item_id(2)));
    assert_eq!(
        panel.apply(&ComposerKey::Char('c')),
        QueueAction::Cancel {
            item: item_id(2),
            revision: 12
        }
    );
    assert_eq!(
        panel.apply(&ComposerKey::Char('J')),
        QueueAction::Move {
            item: item_id(2),
            revision: 12,
            to: QueueMove::After(item_id(3))
        }
    );
    assert_eq!(
        panel.apply(&ComposerKey::Char('K')),
        QueueAction::Edited,
        "the head of the lane cannot move up"
    );
    panel.apply(&ComposerKey::Down);
    assert_eq!(panel.selected(), Some(item_id(3)));
    assert_eq!(
        panel.apply(&ComposerKey::Char('s')),
        QueueAction::SetDelivery {
            item: item_id(3),
            revision: 13,
            delivery: Delivery::NextTurn
        }
    );
    assert_eq!(
        panel.apply(&ComposerKey::Char('K')),
        QueueAction::Move {
            item: item_id(3),
            revision: 13,
            to: QueueMove::Before(item_id(2))
        }
    );
    assert_eq!(panel.apply(&ComposerKey::Char('x')), QueueAction::Unhandled);
}

#[test]
fn the_selection_survives_a_refresh_and_moves_on_when_its_item_leaves() {
    let mut panel = panel(&three());
    panel.apply(&ComposerKey::Down);
    assert_eq!(panel.selected(), Some(item_id(3)));
    panel.update(&three());
    assert_eq!(panel.selected(), Some(item_id(3)));
    panel.update(&queue(vec![item(
        2,
        "first queued",
        ItemState::Queued,
        Some(Delivery::NextTurn),
    )]));
    assert_eq!(panel.selected(), Some(item_id(2)));
}

#[test]
fn a_provisional_row_shows_as_sending_and_is_not_selectable() {
    let view = queue(vec![QueueEntry::Provisional(ProvisionalItem {
        intent: IntentId::new(1),
        kind: Some(ItemKind::Turn),
        preview: "on its way".to_owned(),
        delivery: Some(Delivery::NextTurn),
        overrides: None,
        retry_of: None,
        state: OutboxState::Sent,
        persistence: OutboxPersistence::Stored,
    })]);
    let mut panel = panel(&view);
    assert_eq!(panel.selected(), None);
    assert_eq!(panel.apply(&ComposerKey::Char('c')), QueueAction::Edited);
    let rows: Vec<String> = panel
        .layout(60, 10)
        .iter()
        .map(|row| row.text().to_owned())
        .collect();
    assert!(
        rows.iter()
            .any(|row| row.ends_with("on its way  (sending)")),
        "{rows:#?}"
    );
}

#[test]
fn a_memory_only_provisional_row_is_marked_not_saved() {
    let provisional = |intent, preview: &str, persistence| {
        QueueEntry::Provisional(ProvisionalItem {
            intent: IntentId::new(intent),
            kind: Some(ItemKind::Turn),
            preview: preview.to_owned(),
            delivery: Some(Delivery::NextTurn),
            overrides: None,
            retry_of: None,
            state: OutboxState::Pending,
            persistence,
        })
    };
    let view = queue(vec![
        provisional(1, "kept", OutboxPersistence::Stored),
        provisional(2, "huge", OutboxPersistence::MemoryOnly),
    ]);
    let rows: Vec<String> = panel(&view)
        .layout(80, 10)
        .iter()
        .map(|row| row.text().to_owned())
        .collect();
    let row = |needle: &str| {
        rows.iter()
            .find(|row| row.contains(needle))
            .unwrap_or_else(|| panic!("{needle} in {rows:#?}"))
            .clone()
    };
    assert!(
        row("kept").ends_with("kept  (waiting to send)"),
        "{rows:#?}"
    );
    assert!(
        row("huge").ends_with("huge  (waiting to send)  [not saved]"),
        "{rows:#?}"
    );
}

#[test]
fn a_small_terminal_keeps_the_selected_queue_row_visible() {
    let many: Vec<QueueEntry> = (1..=12)
        .map(|n| {
            item(
                n,
                &format!("item {n}"),
                ItemState::Queued,
                Some(Delivery::NextTurn),
            )
        })
        .collect();
    let mut panel = panel(&queue(many));
    for _ in 0..10 {
        panel.apply(&ComposerKey::Down);
    }
    let rows: Vec<String> = panel
        .layout(40, 4)
        .iter()
        .map(|row| row.text().to_owned())
        .collect();
    assert_eq!(rows.len(), 4, "{rows:#?}");
    assert!(
        rows.iter().any(|row| row.starts_with("› 11. item 11")),
        "{rows:#?}"
    );
}

#[test]
fn the_conflict_prompt_replaces_the_composer_and_takes_only_its_keys() {
    let vt = Vt::new(8, 60);
    let mut ui = terminal(&vt);
    ui.live_mut().set_status(Some("idle".to_owned()));
    let prompt = ChoicePrompt::new("queue edit conflicted: item changed meanwhile")
        .with_choice('r', "rebase")
        .with_choice('d', "discard");
    assert_eq!(prompt.apply(&ComposerKey::Char('R')), Some('r'));
    assert_eq!(prompt.apply(&ComposerKey::Char('d')), Some('d'));
    assert_eq!(prompt.apply(&ComposerKey::Char('x')), None);
    assert_eq!(prompt.apply(&ComposerKey::Submit), None);
    ui.set_choice(Some(prompt));
    ui.draw(None).unwrap();
    ui.draw(None).unwrap();
    assert_eq!(
        &vt.screen()[..3],
        [
            "idle",
            "! queue edit conflicted: item changed meanwhile",
            "  r rebase   d discard"
        ]
    );
    assert!(
        vt.cursor_hidden(),
        "no composer cursor while the prompt shows"
    );
    ui.set_choice(None);
    ui.draw(None).unwrap();
    assert_eq!(&vt.screen()[..2], ["idle", "›"]);
}

#[test]
fn a_question_with_detail_keeps_its_choices_when_there_is_little_room() {
    let prompt = || {
        ChoicePrompt::new("Which model?")
            .with_detail("one\ntwo\nthree\nfour\nfive\nsix\nseven")
            .with_choice('o', "old")
            .with_choice('n', "new")
    };
    let vt = Vt::new(20, 50);
    let mut ui = terminal(&vt);
    ui.set_choice(Some(prompt()));
    ui.draw(None).unwrap();
    ui.draw(None).unwrap();
    let screen = vt.screen();
    assert_eq!(&screen[..3], ["! Which model?", "  one", "  two"]);
    assert_eq!(screen[8], "  o old   n new");

    let vt = Vt::new(6, 50);
    let mut ui = terminal(&vt);
    ui.set_choice(Some(prompt()));
    ui.draw(None).unwrap();
    ui.draw(None).unwrap();
    let screen = vt.screen();
    assert_eq!(screen[0], "! Which model?");
    let at = |wanted: &str| screen.iter().position(|row| row == wanted);
    let cut = at("  Make the window larger to read the rest.").unwrap();
    assert_eq!(at("  o old   n new"), Some(cut + 1));

    let state = ChoicePrompt::new("Which model?").with_detail("Sending your answer");
    ui.set_choice(Some(state));
    ui.draw(None).unwrap();
    assert_eq!(vt.screen()[1], "  Sending your answer");
}
