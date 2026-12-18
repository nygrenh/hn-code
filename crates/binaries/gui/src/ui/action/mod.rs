//! Actions with accessible focus and required explanations.
use crate::prelude::*;

use client_present::Wording;
use iced::advanced::widget::Id;
use iced::widget::{button, container, row, stack, tooltip};
use iced::{Border, Center, Color, Element, Length};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::theme::{self, Control, Elevation, Extent, HAIRLINE, IconSize, Radius, Type};

use super::{Ctx, Line, Spacing, para, shadowed};

pub(super) use focus::{Focus, Ring};

#[cfg(test)]
pub(crate) use step::{control as focus_control_operation, step as focus_operation};
pub(crate) use step::{focus_control, focus_step};

mod focus;
mod step;

/// Opacity of a disabled primary's fill and label.
const DIMMED_FILL: f32 = 0.4;
const DIMMED_LABEL: f32 = 0.75;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ActionKind {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

#[derive(Clone, Debug)]
pub(crate) enum ActionState {
    Enabled(Message),
    Disabled(Wording),
    Pending,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum TipPosition {
    Top,
    #[default]
    Bottom,
}

impl From<TipPosition> for tooltip::Position {
    fn from(position: TipPosition) -> Self {
        match position {
            TipPosition::Top => Self::Top,
            TipPosition::Bottom => Self::Bottom,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Tip {
    label: String,
    detail: Option<String>,
    shortcut: Option<String>,
    position: TipPosition,
}

impl Tip {
    pub(crate) fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            detail: None,
            shortcut: None,
            position: TipPosition::Bottom,
        }
    }

    pub(crate) fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    pub(crate) fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub(crate) const fn position(mut self, position: TipPosition) -> Self {
        self.position = position;
        self
    }

    pub(super) fn from_wording(wording: &Wording) -> Self {
        let mut tip = Self::new(wording.headline.as_ref());
        tip.detail = wording.detail.as_deref().map(str::to_owned);
        tip
    }

    fn text(self) -> String {
        [Some(self.label), self.detail, self.shortcut]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "implements passive component tooltips"
    )]
    pub(crate) fn wrap(self, ctx: Ctx, child: Element<'_, Message>) -> Element<'_, Message> {
        let position = self.position;
        tooltip(child, tip_body(ctx, self.text()), position.into())
            .gap(ctx.space(Spacing::Sm))
            .snap_within_viewport(true)
            .into()
    }
}

pub(super) fn tip_body<'a>(ctx: Ctx, text: String) -> Element<'a, Message> {
    shadowed(
        container(para(ctx, text, Type::Small, ctx.pal.text))
            .max_width(ctx.extent(Extent::Tooltip))
            .padding(ctx.space(Spacing::Sm))
            .style(theme::tooltip(ctx.pal, ctx.radius(Radius::Sm))),
        ctx.elevation(Elevation::Tip),
        ctx.radius(Radius::Sm),
    )
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct ActionKey {
    id: Option<Id>,
    label: String,
    state: std::mem::Discriminant<ActionState>,
    command: Option<std::mem::Discriminant<Message>>,
}

#[derive(Clone, Debug)]
pub(crate) struct Action {
    label: String,
    icon: Option<Icon>,
    kind: ActionKind,
    state: ActionState,
    tip: Option<Tip>,
    icon_only: bool,
    selected: bool,
    checked: bool,
    width: Length,
    tall: bool,
    id: Option<Id>,
    count: Option<usize>,
}

impl Action {
    pub(crate) fn new(label: impl Into<String>, kind: ActionKind, state: ActionState) -> Self {
        Self {
            label: label.into(),
            icon: None,
            kind,
            state,
            tip: None,
            icon_only: false,
            selected: false,
            checked: false,
            width: Length::Shrink,
            tall: false,
            id: None,
            count: None,
        }
    }

    pub(crate) fn icon_only(icon: Icon, tip: Tip, kind: ActionKind, state: ActionState) -> Self {
        Self {
            icon_only: true,
            tip: Some(tip.clone()),
            ..Self::new(tip.label, kind, state).icon(icon)
        }
    }

    pub(crate) const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub(crate) fn tip(mut self, tip: Tip) -> Self {
        self.tip = Some(tip);
        self
    }

    pub(crate) const fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Outlines the picked option of a set in the accent.
    pub(crate) const fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub(crate) const fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// A form-height button with a centred label, for the one main action of a screen.
    pub(crate) const fn tall(mut self) -> Self {
        self.tall = true;
        self
    }

    /// Identifies the action and its target across view rebuilds.
    pub(crate) fn id(mut self, id: impl Into<Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// A count pill over the corner; it never changes the action's size.
    pub(crate) fn count(mut self, count: usize, wording: impl Into<String>) -> Self {
        if count > 0 {
            self.count = Some(count);
            let wording = wording.into();
            self.tip = self.tip.map(|tip| tip.detail(wording));
        }
        self
    }

    pub(super) fn overflow_key(&self) -> ActionKey {
        let command = match &self.state {
            ActionState::Enabled(message) => Some(std::mem::discriminant(message)),
            ActionState::Disabled(_) | ActionState::Pending => None,
        };
        ActionKey {
            id: self.id.clone(),
            label: self.label.clone(),
            state: std::mem::discriminant(&self.state),
            command,
        }
    }

    pub(super) fn menu_entry(&self) -> crate::app::layers::ChoiceEntry {
        use crate::app::layers::{ChoiceEntry, ChoiceState};

        let state = match &self.state {
            ActionState::Enabled(message) => ChoiceState::Enabled(message.clone()),
            ActionState::Disabled(reason) => ChoiceState::Disabled(reason.clone()),
            ActionState::Pending => ChoiceState::Pending,
        };
        ChoiceEntry {
            label: self.label.clone(),
            state,
        }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "implements semantic actions using iced buttons"
    )]
    pub(crate) fn view<'a>(self, ctx: Ctx) -> Element<'a, Message> {
        let p = ctx.pal;
        let pending = matches!(self.state, ActionState::Pending);
        let (press, status_tip) = match self.state {
            ActionState::Enabled(press) => (Some(press), None),
            ActionState::Disabled(reason) => (None, Some(Tip::from_wording(&reason))),
            ActionState::Pending => (None, Some(Tip::new("Waiting for confirmation"))),
        };
        let enabled = press.is_some();
        let kind = self.kind;
        let selected = self.selected;
        let checked = self.checked;
        let filled = kind == ActionKind::Primary;
        let foreground = if filled {
            let on = action_foreground(p.accent, p.on_accent);
            if enabled {
                on
            } else {
                theme::alpha(on, DIMMED_LABEL)
            }
        } else if enabled {
            p.text
        } else {
            p.muted
        };
        let identity = self.label.clone();
        let radius = ctx.radius(Radius::Sm);
        let mut face = row![].spacing(ctx.space(Spacing::Sm)).align_y(Center);
        if pending && self.icon_only {
            face = face.push(Line::new(ctx, "…").size(Type::Prose).color(foreground));
        } else if let Some(i) = self.icon {
            face = face.push(icon(i, ctx.icon_size(IconSize::Md), foreground));
        }
        if !self.icon_only {
            let label = if pending {
                format!("{} · Waiting", self.label)
            } else {
                self.label
            };
            face = face.push(Line::new(ctx, label).size(Type::Small).color(foreground));
        }
        let tall = self.tall;
        let face: Element<'a, Message> = if tall {
            container(face)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .into()
        } else {
            face.into()
        };
        let padding = if self.icon_only {
            [ctx.space(Spacing::Sm), ctx.space(Spacing::Sm)]
        } else {
            [ctx.space(Spacing::Sm), ctx.space(Spacing::Md)]
        };
        let mut ctrl = button(face).width(self.width).padding(padding);
        if tall {
            ctrl = ctrl.height(ctx.control(Control::Lg));
        }
        let ctrl = ctrl
            .clip(true)
            .style(move |_, status| {
                let active = matches!(status, button::Status::Hovered | button::Status::Pressed);
                let background = match kind {
                    ActionKind::Primary if enabled => Some(p.accent),
                    ActionKind::Primary => Some(theme::alpha(p.accent, DIMMED_FILL)),
                    _ if active || selected => Some(if selected { p.active } else { p.hover }),
                    _ => None,
                };
                let border = match kind {
                    _ if checked => p.accent,
                    ActionKind::Danger => p.red,
                    ActionKind::Secondary => p.border_strong,
                    ActionKind::Primary | ActionKind::Ghost => Color::TRANSPARENT,
                };
                button::Style {
                    background: background.map(iced::Background::Color),
                    border: Border {
                        color: border,
                        width: if border == Color::TRANSPARENT {
                            0.0
                        } else {
                            HAIRLINE
                        },
                        radius: radius.into(),
                    },
                    text_color: foreground,
                    ..button::Style::default()
                }
            })
            .on_press_maybe(press.clone());
        let ring = if enabled && kind == ActionKind::Primary {
            Ring::on(p.accent, foreground)
        } else {
            Ring::on(if selected { p.active } else { p.hover }, p.text)
        };
        let ctrl = Focus::new(ctrl.into(), press, ring, radius, self.id, identity);
        let ctrl = Element::from(ctrl);
        let ctrl = match self.count {
            Some(count) => stack![ctrl, count_pill(ctx, count)].into(),
            None => ctrl,
        };
        match status_tip.or(self.tip) {
            Some(tip) => tip.wrap(ctx, ctrl),
            None => ctrl,
        }
    }
}

/// The count in the top-right corner, drawn over the action so it takes no room.
fn count_pill<'a>(ctx: Ctx, count: usize) -> Element<'a, Message> {
    let p = ctx.pal;
    let radius = ctx.radius(Radius::Sm);
    let text = if count > 9 {
        "9+".to_owned()
    } else {
        count.to_string()
    };
    let pill = container(Line::new(ctx, text).size(Type::Micro).color(p.on_accent))
        .padding([0.0, ctx.space(Spacing::Xs)])
        .style(move |_| container::Style {
            background: Some(p.accent.into()),
            border: Border {
                radius: radius.into(),
                ..Border::default()
            },
            ..container::Style::default()
        });
    container(pill)
        .align_right(Length::Fill)
        .align_top(Length::Fill)
        .into()
}

pub(crate) fn icon_button<'a>(
    ctx: Ctx,
    icon: Icon,
    tip: Tip,
    message: Message,
) -> Element<'a, Message> {
    Action::icon_only(icon, tip, ActionKind::Ghost, ActionState::Enabled(message)).view(ctx)
}

pub(super) fn action_foreground(background: Color, preferred: Color) -> Color {
    if contrast(background, preferred) >= 4.5 {
        preferred
    } else {
        most_contrast(background)
    }
}

pub(super) fn focus_color(background: Color, preferred: Color) -> Color {
    if contrast(background, preferred) >= 3.0 {
        preferred
    } else {
        most_contrast(background)
    }
}

fn most_contrast(background: Color) -> Color {
    if contrast(background, Color::BLACK) >= contrast(background, Color::WHITE) {
        Color::BLACK
    } else {
        Color::WHITE
    }
}

pub(crate) fn contrast(a: Color, b: Color) -> f32 {
    fn luminance(c: Color) -> f32 {
        fn linear(channel: f32) -> f32 {
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        }
        linear(c.r) * 0.2126 + linear(c.g) * 0.7152 + linear(c.b) * 0.0722
    }
    let a = luminance(a);
    let b = luminance(b);
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests;
