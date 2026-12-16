//! A controlled choice list that participates in layer focus and dismissal.
use crate::prelude::*;

use iced::widget::column;
use iced::{Element, Fill, Task};

use crate::ui::{Ctx, Spot};
use crate::wizard::anchored;

use super::super::{App, Layer, LayerId, Message};

#[derive(Clone, Debug)]
pub(crate) struct Choices {
    title: String,
    entries: Vec<ChoiceEntry>,
    selected: usize,
    /// An anchored dropdown with this entry ticked, instead of a modal list.
    dropdown: Option<usize>,
    /// The control the dropdown opens above; under the top bar without one.
    above: Option<Spot>,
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
            dropdown: None,
            above: None,
        }
    }

    /// Shows the list as a dropdown under the top bar, with entry `picked` ticked.
    pub(crate) const fn dropdown(mut self, picked: usize) -> Self {
        self.dropdown = Some(picked);
        self
    }

    /// Opens the dropdown above the control drawn at `spot`.
    pub(crate) fn above(mut self, spot: Spot) -> Self {
        self.above = Some(spot);
        self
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

fn choice_control(id: LayerId, index: usize) -> String {
    format!("choice:{id:?}:{index}")
}

fn close_control(id: LayerId) -> String {
    format!("choice:{id:?}:close")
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
                    return self.focus_choice();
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

    pub(crate) fn focus_choice(&self) -> Task<Message> {
        let (Some(id), Some(Layer::Choices(menu))) = (self.layers.focus_key(), self.layers.top())
        else {
            return Task::none();
        };
        let widget = if menu
            .entries
            .get(menu.selected)
            .is_some_and(ChoiceEntry::enabled)
        {
            choice_control(id, menu.selected)
        } else {
            close_control(id)
        };
        crate::ui::focus_control(widget)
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

pub(in crate::app) fn view<'a>(
    choices: &'a Choices,
    id: LayerId,
    ctx: Ctx,
) -> Element<'a, Message> {
    use crate::ui::{Action, ActionKind, ActionState, Modal, ModalSize};

    if let Some(picked) = choices.dropdown {
        return dropdown(choices, picked, id, ctx);
    }
    let rows = choices.entries.iter().enumerate().map(|(index, entry)| {
        let state = match &entry.state {
            ChoiceState::Enabled(_) => {
                ActionState::Enabled(Message::Choices(ChoiceMsg::Pick(id, index)))
            }
            ChoiceState::Disabled(reason) => ActionState::Disabled(reason.clone()),
            ChoiceState::Pending => ActionState::Pending,
        };
        Action::new(entry.label.clone(), ActionKind::Ghost, state)
            .id(choice_control(id, index))
            .selected(choices.selected == index)
            .width(Fill)
            .view(ctx)
    });
    let close = Message::Choices(ChoiceMsg::Close(id));
    Modal::new(
        ctx,
        choices.title.clone(),
        ModalSize::Small,
        anchored(column(rows)),
        [
            Action::new("Close", ActionKind::Secondary, ActionState::Enabled(close))
                .id(close_control(id)),
        ],
        None,
    )
    .into()
}

/// The list as a menu by its control; a press outside closes it.
fn dropdown<'a>(
    choices: &'a Choices,
    picked: usize,
    id: LayerId,
    ctx: Ctx,
) -> Element<'a, Message> {
    use iced::widget::{Space, container, mouse_area, stack};

    use crate::theme::{Control, Elevation, Extent, Radius};
    use crate::ui::{ActionState, ChoiceRow, Mark, Menu, Spacing, shadowed};

    let rows = choices.entries.iter().enumerate().map(|(index, entry)| {
        let state = match &entry.state {
            ChoiceState::Enabled(_) => {
                ActionState::Enabled(Message::Choices(ChoiceMsg::Pick(id, index)))
            }
            ChoiceState::Disabled(reason) => ActionState::Disabled(reason.clone()),
            ChoiceState::Pending => ActionState::Pending,
        };
        ChoiceRow::new(entry.label.clone(), Mark::Tick(index == picked), state)
            .id(choice_control(id, index))
    });
    let menu = shadowed(
        Menu::new(Extent::Menu, rows).view(ctx),
        ctx.elevation(Elevation::Overlay),
        ctx.radius(Radius::Lg),
    );
    let backdrop = mouse_area(Space::new().width(Fill).height(Fill))
        .on_press(Message::Choices(ChoiceMsg::Close(id)));
    let placed = container(menu).width(Fill).height(Fill);
    let placed = match choices.above.as_ref().and_then(Spot::bounds) {
        Some(anchor) => {
            let window = ctx.window();
            let margin = ctx.space(Spacing::Sm);
            let widest = window.width - ctx.extent(Extent::Menu) - margin;
            placed.align_bottom(Fill).padding(iced::Padding {
                left: anchor.x.min(widest).max(margin),
                bottom: window.height - anchor.y + margin,
                ..iced::Padding::ZERO
            })
        }
        None => placed.align_right(Fill).padding(iced::Padding {
            top: ctx.control(Control::Lg) + ctx.space(Spacing::Sm),
            right: ctx.space(Spacing::Lg),
            ..iced::Padding::ZERO
        }),
    };
    stack![backdrop, placed].into()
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
    fn the_pane_menu_is_a_dropdown_that_ticks_the_active_pane() {
        let model = crate::demo::model().unwrap();
        let mut app = App::new(model, crate::persist::UiState::default(), true, None);
        drop(app.update(Message::PaneMenu));
        let menu = app.layers.choices().unwrap();
        assert_eq!(menu.dropdown, Some(app.pane_picked()));
        assert!(menu.entries.iter().all(|entry| !entry.label.contains('—')));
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
    #[test]
    fn arrow_then_enter_activates_the_highlighted_choice() {
        use iced::futures::{FutureExt, StreamExt};
        use iced::keyboard::{self, Key, Location, Modifiers, key};
        use iced::{Event, Font, Pixels, Size, mouse};
        use iced_runtime::{
            Action as Effect, task,
            user_interface::{Cache, UserInterface},
        };

        let key_press = |named, code| keyboard::Event::KeyPressed {
            key: Key::Named(named),
            modified_key: Key::Named(named),
            physical_key: key::Physical::Code(code),
            location: Location::Standard,
            modifiers: Modifiers::default(),
            text: None,
            repeat: false,
        };
        let run = |view: &mut UserInterface<'_, Message, iced::Theme, iced::Renderer>,
                   renderer: &iced::Renderer,
                   task| {
            let Some(mut actions) = task::into_stream(task) else {
                return;
            };
            while let Some(Some(effect)) = actions.next().now_or_never() {
                if let Effect::Widget(mut operation) = effect {
                    view.operate(renderer, operation.as_mut());
                    while let iced::advanced::widget::operation::Outcome::Chain(mut next) =
                        operation.finish()
                    {
                        view.operate(renderer, next.as_mut());
                        operation = next;
                    }
                }
            }
        };
        let model = crate::demo::model().unwrap();
        let mut app = App::new(model, crate::persist::UiState::default(), true, None);
        let width_before = app.sidebar;
        let open = app.update(Message::Choices(ChoiceMsg::Open(Box::new(Choices::new(
            "Commands",
            vec![
                ChoiceEntry {
                    label: "Reset layout".into(),
                    state: ChoiceState::Enabled(Message::ResetLayout),
                },
                ChoiceEntry {
                    label: "Toggle sidebar".into(),
                    state: ChoiceState::Enabled(Message::ToggleSidebar),
                },
            ],
            0,
        )))));
        let mut renderer =
            iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(Font::DEFAULT, Pixels(14.0)));
        let size = Size::new(480.0, 400.0);
        let mut view = UserInterface::build(app.view(), size, Cache::default(), &mut renderer);
        run(&mut view, &renderer, open);
        let cache = view.into_cache();

        let arrow = app.update(Message::Key(
            key_press(key::Named::ArrowDown, key::Code::ArrowDown),
            iced::event::Status::Ignored,
        ));
        let mut view = UserInterface::build(app.view(), size, cache, &mut renderer);
        run(&mut view, &renderer, arrow);
        let mut messages = Vec::new();
        let mut clipboard = iced::advanced::clipboard::Null;
        let _ = view.update(
            &[Event::Keyboard(key_press(
                key::Named::Enter,
                key::Code::Enter,
            ))],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard,
            &mut messages,
        );
        drop(view);
        assert!(matches!(
            messages.as_slice(),
            [Message::Choices(ChoiceMsg::Pick(_, 1))]
        ));
        for message in messages {
            drop(app.update(message));
        }
        assert_ne!(app.sidebar, width_before);
    }
}
