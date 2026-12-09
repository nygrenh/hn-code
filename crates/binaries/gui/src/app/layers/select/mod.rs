//! A controlled choice list that participates in layer focus and dismissal.
use crate::prelude::*;

use std::fmt::Display;

use iced::widget::{Space, button, column, container, row, scrollable};
use iced::{Element, Fill, Task};

use crate::theme;
use crate::ui::{Look, MEDIUM};
use crate::wizard::{anchored, focus_card};

use super::super::{App, Layer, LayerId, Message};

#[derive(Clone, Debug)]
pub(crate) struct Choices {
    title: String,
    entries: Vec<ChoiceEntry>,
    selected: usize,
}

impl Choices {
    pub(crate) fn new(
        title: impl Into<String>,
        entries: Vec<ChoiceEntry>,
        selected: usize,
    ) -> Self {
        let selected = entries
            .get(selected)
            .filter(|entry| entry.enabled())
            .map(|_| selected)
            .or_else(|| entries.iter().position(ChoiceEntry::enabled))
            .unwrap_or_default();
        Self {
            title: title.into(),
            entries,
            selected,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ChoiceEntry {
    pub(crate) label: String,
    pub(crate) state: ChoiceState,
}

impl ChoiceEntry {
    fn enabled(&self) -> bool {
        matches!(self.state, ChoiceState::Enabled(_))
    }
}

#[derive(Clone, Debug)]
pub(crate) enum ChoiceState {
    Enabled(Message),
    Disabled(client_present::Wording),
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "pending action overflow uses this state")
    )]
    Pending,
}

#[derive(Clone, Debug)]
pub(crate) enum ChoiceMsg {
    Open(Box<Choices>),
    Move(i32),
    Pick(LayerId, usize),
    Submit,
    Close(LayerId),
}

pub(crate) fn pick_button<'a, T: Display + PartialEq>(
    l: Look,
    title: &str,
    options: impl IntoIterator<Item = T>,
    current: Option<&T>,
    pick: impl Fn(T) -> Message,
) -> Element<'a, Message> {
    let p = l.pal;
    let mut selected = 0;
    let mut entries = Vec::new();
    for option in options {
        if current == Some(&option) {
            selected = entries.len();
        }
        entries.push(ChoiceEntry {
            label: option.to_string(),
            state: ChoiceState::Enabled(pick(option)),
        });
    }
    let label = current.map_or_else(|| title.to_owned(), ToString::to_string);
    let menu = (!entries.is_empty()).then(|| {
        Message::Choices(ChoiceMsg::Open(Box::new(Choices::new(
            title, entries, selected,
        ))))
    });
    button(l.label(format!("{label} ▾"), 12.0, p.text))
        .padding([3, 8])
        .style(theme::outline(p))
        .on_press_maybe(menu)
        .into()
}

impl App {
    pub(crate) fn choices_update(&mut self, message: ChoiceMsg) -> Task<Message> {
        match message {
            ChoiceMsg::Open(menu) => self.layers.set_choices(Some(*menu)),
            ChoiceMsg::Close(id) => {
                if self.layers.is_top_choice(id) {
                    self.layers.set_choices(None);
                }
            }
            ChoiceMsg::Move(delta) => {
                if matches!(self.layers.top(), Some(Layer::Choices(_)))
                    && let Some(menu) = self.layers.choices_mut()
                {
                    let candidate = if delta < 0 {
                        (0..menu.selected).rev().find(|index| {
                            menu.entries.get(*index).is_some_and(ChoiceEntry::enabled)
                        })
                    } else {
                        (menu.selected.saturating_add(1)..menu.entries.len()).find(|index| {
                            menu.entries.get(*index).is_some_and(ChoiceEntry::enabled)
                        })
                    };
                    if let Some(index) = candidate {
                        menu.selected = index;
                    }
                }
            }
            ChoiceMsg::Pick(id, index) => {
                if self.layers.is_top_choice(id) {
                    return self.pick_choice(index);
                }
            }
            ChoiceMsg::Submit => {
                if let Some(Layer::Choices(menu)) = self.layers.top() {
                    let index = menu.selected;
                    return self.pick_choice(index);
                }
            }
        }
        Task::none()
    }

    fn pick_choice(&mut self, index: usize) -> Task<Message> {
        let picked = self
            .layers
            .choices()
            .and_then(|menu| menu.entries.get(index))
            .and_then(|entry| match &entry.state {
                ChoiceState::Enabled(action) => Some(action.clone()),
                ChoiceState::Disabled(_) | ChoiceState::Pending => None,
            });
        if let Some(action) = picked {
            self.layers.set_choices(None);
            return self.update(action);
        }
        Task::none()
    }
}

pub(in crate::app) fn view<'a>(choices: &'a Choices, id: LayerId, l: Look) -> Element<'a, Message> {
    let p = l.pal;
    let rows = choices.entries.iter().enumerate().map(|(index, entry)| {
        let select = Message::Choices(ChoiceMsg::Pick(id, index));
        let button = button(l.label(
            entry.label.as_str(),
            13.0,
            if entry.enabled() { p.text } else { p.faint },
        ))
        .padding([4, 8])
        .width(Fill)
        .style(theme::nav(p, choices.selected == index))
        .on_press_maybe(entry.enabled().then(|| select.clone()));
        match &entry.state {
            ChoiceState::Enabled(_) => focus_card(button, select, p.accent).into(),
            ChoiceState::Disabled(reason) => l.tip(
                button,
                reason.headline.as_ref(),
                None,
                iced::widget::tooltip::Position::Bottom,
            ),
            ChoiceState::Pending => l.tip(
                button,
                "Waiting for confirmation",
                None,
                iced::widget::tooltip::Position::Bottom,
            ),
        }
    });
    let close_message = Message::Choices(ChoiceMsg::Close(id));
    let close_button = button(l.label("Close", 12.0, p.muted))
        .padding([3, 8])
        .style(theme::outline(p))
        .on_press(close_message.clone());
    let content = column![
        row![
            l.label(choices.title.as_str(), 13.5, p.text).font(MEDIUM),
            Space::new().width(Fill),
            focus_card(close_button, close_message, p.accent),
        ]
        .align_y(iced::Center),
        scrollable(column(rows).spacing(2)).height(Fill),
    ]
    .spacing(8);
    let panel = container(anchored(content))
        .max_width(360)
        .max_height(300)
        .padding(12)
        .style(theme::bordered(p, p.surface, theme::R_MD));
    container(panel)
        .center(Fill)
        .style(theme::flat(theme::alpha(p.bg, 0.55)))
        .into()
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    use super::*;

    #[test]
    fn disabled_and_pending_choices_neither_dispatch_nor_receive_navigation() {
        let mut app = App::new(
            crate::model::Model::default(),
            crate::persist::UiState::default(),
            true,
            None,
        );
        let before = app.sidebar;
        let entries = vec![
            ChoiceEntry {
                label: "Unavailable".into(),
                state: ChoiceState::Disabled(client_present::Wording::label("Unavailable")),
            },
            ChoiceEntry {
                label: "Run".into(),
                state: ChoiceState::Enabled(Message::ToggleSidebar),
            },
            ChoiceEntry {
                label: "Waiting".into(),
                state: ChoiceState::Pending,
            },
            ChoiceEntry {
                label: "More".into(),
                state: ChoiceState::Enabled(Message::PaneMenu),
            },
        ];
        drop(app.choices_update(ChoiceMsg::Open(Box::new(Choices::new(
            "Commands", entries, 0,
        )))));
        assert_eq!(app.layers.choices().unwrap().selected, 1);
        let id = app.layers.focus_key().unwrap();
        for index in [0, 2] {
            drop(app.choices_update(ChoiceMsg::Pick(id, index)));
            assert!(matches!(app.layers.top(), Some(Layer::Choices(_))));
            assert_eq!(app.sidebar, before);
        }
        drop(app.choices_update(ChoiceMsg::Move(1)));
        assert_eq!(app.layers.choices().unwrap().selected, 3);
        drop(app.choices_update(ChoiceMsg::Move(-1)));
        drop(app.choices_update(ChoiceMsg::Submit));
        assert_ne!(app.sidebar, before);
        assert!(app.layers.choices().is_none());
    }
    #[test]
    fn click_from_a_replaced_menu_cannot_select_or_close_its_replacement() {
        let mut app = App::new(
            crate::model::Model::default(),
            crate::persist::UiState::default(),
            true,
            None,
        );
        let menu = || {
            Box::new(Choices::new(
                "One choice",
                vec![ChoiceEntry {
                    label: "Toggle sidebar".into(),
                    state: ChoiceState::Enabled(Message::ToggleSidebar),
                }],
                0,
            ))
        };
        drop(app.choices_update(ChoiceMsg::Open(menu())));
        let old = app.layers.focus_key().unwrap();
        drop(app.choices_update(ChoiceMsg::Open(menu())));
        let new = app.layers.focus_key().unwrap();
        assert_ne!(old, new);
        let before = app.sidebar;
        drop(app.choices_update(ChoiceMsg::Pick(old, 0)));
        drop(app.choices_update(ChoiceMsg::Close(old)));
        assert_eq!(app.layers.focus_key(), Some(new));
        assert_eq!(app.sidebar, before);
        drop(app.choices_update(ChoiceMsg::Pick(new, 0)));
        assert_ne!(app.sidebar, before);
        assert!(app.layers.choices().is_none());
    }
}
