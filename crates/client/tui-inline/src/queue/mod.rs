//! The queue panel: a session's live lanes in the live region, with a selected
//! item the keys act on (S3-1 §3.6).
use crate::prelude::*;

use client_present::{Case, delivery, item_state, lane_kind, outbox_state, queue_row_text};
use client_state::re_exports::ItemId;
use client_state::view::{
    Delivery, ItemState, OutboxPersistence, QueueEntry, QueueMove, QueueView, WorkItemView,
};

use crate::composer::ComposerKey;
use crate::text::prefixed_rows;

/// Title row while the panel has the keys.
const FOCUSED: &str = "queue · ↑↓ select · K/J move · s change delivery · c cancel · Esc done";
/// Title row otherwise.
const UNFOCUSED: &str = "queue · Ctrl-O edit";

/// One panel row.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Entry {
    lane: usize,
    item: Option<ItemId>,
    revision: u32,
    queued: bool,
    /// The turn's delivery; `None` for items without one.
    delivery: Option<Delivery>,
    text: String,
}

impl Entry {
    fn selectable(&self) -> bool {
        self.item.is_some() && self.queued
    }
}

/// What a panel key asks for. Edits carry the revision they were made against.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum QueueAction {
    /// The panel does not use this key.
    Unhandled,
    /// Only the selection changed; redraw.
    Edited,
    /// Cancel the selected item.
    Cancel {
        /// The item.
        item: ItemId,
        /// Its shown revision.
        revision: u32,
    },
    /// Move the selected item within its lane.
    Move {
        /// The item.
        item: ItemId,
        /// Its shown revision.
        revision: u32,
        /// Where to.
        to: QueueMove,
    },
    /// Change the selected turn's delivery (steer toggle).
    SetDelivery {
        /// The item.
        item: ItemId,
        /// Its shown revision.
        revision: u32,
        /// The new delivery.
        delivery: Delivery,
    },
}

/// The non-terminal rows of a queue with a selection that survives refreshes.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct QueuePanel {
    lanes: Vec<String>,
    entries: Vec<Entry>,
    selected: Option<ItemId>,
    focused: bool,
}

impl QueuePanel {
    /// An empty panel.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the rows with `view`'s queued, running and provisional items,
    /// keeping the selection while its item is still selectable.
    pub fn update(&mut self, view: &QueueView) {
        self.lanes.clear();
        self.entries.clear();
        for lane in &view.lanes {
            let index = self.lanes.len();
            let before = self.entries.len();
            let mut position = 0_usize;
            for entry in &lane.entries {
                let row = match entry {
                    QueueEntry::Item(row) if is_live(&row.item) => {
                        position += 1;
                        item_entry(
                            index,
                            position,
                            &row.item,
                            &queue_row_text(entry),
                            !row.is_settled(),
                        )
                    }
                    QueueEntry::Provisional(provisional) => Entry {
                        lane: index,
                        item: None,
                        revision: 0,
                        queued: false,
                        delivery: provisional.delivery,
                        text: format!(
                            "   …  {}  ({}){}",
                            queue_row_text(entry),
                            outbox_state(provisional.state).headline(Case::Lower),
                            // Lost if hn-code exits before the master confirms it.
                            if provisional.persistence == OutboxPersistence::MemoryOnly {
                                "  [not saved]"
                            } else {
                                ""
                            }
                        ),
                    },
                    QueueEntry::Item(_) => continue,
                };
                self.entries.push(row);
            }
            if self.entries.len() > before {
                let key = lane
                    .key
                    .as_deref()
                    .map(|key| format!(" {key}"))
                    .unwrap_or_default();
                self.lanes
                    .push(format!("{}{key}", lane_kind(lane.kind).headline));
            }
        }
        let keep = self.selected.is_some_and(|item| {
            self.entries
                .iter()
                .any(|entry| entry.selectable() && entry.item == Some(item))
        });
        if !keep {
            self.selected = self
                .entries
                .iter()
                .find(|entry| entry.selectable())
                .and_then(|entry| entry.item);
        }
    }

    /// Whether there is nothing to show.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The selected item.
    pub const fn selected(&self) -> Option<ItemId> {
        self.selected
    }

    /// Whether the panel takes the keys; only then is the selection marked.
    pub const fn focused(&self) -> bool {
        self.focused
    }

    /// Gives the panel the keys, or takes them back.
    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// Applies one key: `↑`/`k` and `↓`/`j` select, `K`/`J` move up or down,
    /// `s` toggles change delivery, `c` or Delete cancels.
    pub fn apply(&mut self, key: &ComposerKey) -> QueueAction {
        match key {
            ComposerKey::Up | ComposerKey::Char('k') => self.step(false),
            ComposerKey::Down | ComposerKey::Char('j') => self.step(true),
            ComposerKey::Char('K') => self.shift(false),
            ComposerKey::Char('J') => self.shift(true),
            ComposerKey::Char('s') => self.toggle_steer(),
            ComposerKey::Char('c') | ComposerKey::Delete => self
                .current()
                .and_then(|entry| {
                    entry.item.map(|item| QueueAction::Cancel {
                        item,
                        revision: entry.revision,
                    })
                })
                .unwrap_or(QueueAction::Edited),
            _ => QueueAction::Unhandled,
        }
    }

    fn current(&self) -> Option<&Entry> {
        let selected = self.selected?;
        self.entries
            .iter()
            .find(|entry| entry.item == Some(selected))
    }

    fn selectable(&self) -> Vec<&Entry> {
        self.entries
            .iter()
            .filter(|entry| entry.selectable())
            .collect()
    }

    fn step(&mut self, down: bool) -> QueueAction {
        let rows = self.selectable();
        let at = rows.iter().position(|entry| entry.item == self.selected);
        let next = match (at, down) {
            (None, _) => rows.first(),
            (Some(at), true) => rows.get(at + 1).or_else(|| rows.get(at)),
            (Some(at), false) => rows.get(at.saturating_sub(1)),
        };
        self.selected = next.and_then(|entry| entry.item);
        QueueAction::Edited
    }

    /// Moves the selection past its queued neighbour in the same lane.
    fn shift(&self, down: bool) -> QueueAction {
        let Some(current) = self.current() else {
            return QueueAction::Edited;
        };
        let lane: Vec<&Entry> = self
            .selectable()
            .into_iter()
            .filter(|entry| entry.lane == current.lane)
            .collect();
        let Some(at) = lane.iter().position(|entry| entry.item == current.item) else {
            return QueueAction::Edited;
        };
        let neighbour = if down {
            lane.get(at + 1)
        } else {
            at.checked_sub(1).and_then(|before| lane.get(before))
        };
        match (current.item, neighbour.and_then(|entry| entry.item)) {
            (Some(item), Some(anchor)) => QueueAction::Move {
                item,
                revision: current.revision,
                to: if down {
                    QueueMove::After(anchor)
                } else {
                    QueueMove::Before(anchor)
                },
            },
            _ => QueueAction::Edited,
        }
    }

    fn toggle_steer(&self) -> QueueAction {
        let Some(current) = self.current() else {
            return QueueAction::Edited;
        };
        match (current.item, current.delivery) {
            (Some(item), Some(delivery)) => QueueAction::SetDelivery {
                item,
                revision: current.revision,
                delivery: match delivery {
                    Delivery::Steer => Delivery::NextTurn,
                    Delivery::NextTurn => Delivery::Steer,
                },
            },
            _ => QueueAction::Edited,
        }
    }

    /// Rows within `max_rows`: a title, then lane headers and items. When they
    /// do not fit, the window keeps the selected row.
    pub fn layout(&self, width: u16, max_rows: usize) -> Vec<Row> {
        if max_rows == 0 || self.entries.is_empty() {
            return Vec::new();
        }
        let wrap = WrapWidth::Columns(width);
        let title = if self.focused { FOCUSED } else { UNFOCUSED };
        let mut rows = vec![Row::truncated(title, RowStyle::Dim, wrap)];
        let mut body = Vec::new();
        let mut selected_row = None;
        let mut lane = None;
        for entry in &self.entries {
            if lane != Some(entry.lane) {
                lane = Some(entry.lane);
                let title = self
                    .lanes
                    .get(entry.lane)
                    .map_or("Queue group", String::as_str);
                body.push(Row::truncated(title, RowStyle::Bold, wrap));
            }
            let chosen = self.focused && entry.item.is_some() && entry.item == self.selected;
            if chosen {
                selected_row = Some(body.len());
            }
            let marker = if chosen { ("› ", "  ") } else { ("  ", "  ") };
            let mut lines = prefixed_rows(&entry.text, wrap, RowStyle::Plain, marker);
            lines.truncate(1);
            body.extend(lines);
        }
        let room = max_rows - 1;
        if body.len() > room {
            let anchor = selected_row.unwrap_or(0);
            let start = anchor
                .saturating_sub(room.saturating_sub(1))
                .min(body.len() - room);
            body = body.into_iter().skip(start).take(room).collect();
        }
        rows.extend(body);
        rows
    }
}

fn is_live(item: &WorkItemView) -> bool {
    matches!(
        item.state,
        ItemState::Queued | ItemState::Running | ItemState::Stopping
    )
}

fn item_entry(
    lane: usize,
    position: usize,
    item: &WorkItemView,
    label: &str,
    pending: bool,
) -> Entry {
    let mut text = format!("{position:>2}. {label}");
    if item.delivery == Some(Delivery::Steer) {
        text.push_str(&format!(
            "  [{}]",
            delivery(Delivery::Steer).headline(Case::Lower)
        ));
    }
    if item.state != ItemState::Queued {
        text.push_str(&format!(
            "  ({})",
            item_state(item.state).headline(Case::Lower)
        ));
    }
    if pending {
        text.push_str("  (saving)");
    }
    Entry {
        lane,
        item: Some(*item.id.id()),
        revision: item.revision,
        queued: item.state == ItemState::Queued,
        delivery: item.delivery,
        text,
    }
}
