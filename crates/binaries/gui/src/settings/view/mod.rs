//! Settings sections inside the shared modal.
use crate::prelude::*;

use crate::ui::Spacing;

use iced::Element;
use iced::widget::column;

use crate::anim::standard;
use crate::app::Message;
use crate::ui::{
    Action, ActionKind, ActionState, Choice, Ctx, Modal as Panel, ModalSize, Swatch, SwitchState,
    choice, section, swatches, switch,
};

use super::{
    Accent, CODE_RANGE, DesktopPolicy, Modal, SIDEBAR_RANGE, Settings, SettingsMsg, ThemeMode,
    UI_RANGE,
};

use controls::{field, stepper};

mod controls;

fn msg(m: SettingsMsg) -> Message {
    Message::Settings(m)
}

fn body<'a>(ctx: Ctx, s: Settings) -> Element<'a, Message> {
    let theme = choice(
        ctx,
        ThemeMode::ALL.map(|value| {
            Choice::new(
                value.name(),
                ActionState::Enabled(msg(SettingsMsg::Theme(value))),
            )
        }),
        ThemeMode::ALL.iter().position(|value| *value == s.theme),
    );
    let desktop = choice(
        ctx,
        DesktopPolicy::ALL.map(|value| {
            Choice::new(
                value.name(),
                ActionState::Enabled(msg(SettingsMsg::Desktop(value))),
            )
        }),
        DesktopPolicy::ALL
            .iter()
            .position(|value| *value == s.desktop),
    );
    let accents = swatches(
        ctx,
        Accent::ALL.map(|value| {
            let pal = crate::theme::Pal::themed(ctx.pal.dark, value);
            Swatch {
                label: value.name().to_owned(),
                color: pal.accent,
                on: pal.on_accent,
                state: ActionState::Enabled(msg(SettingsMsg::Accent(value))),
            }
        }),
        Accent::ALL.iter().position(|value| *value == s.accent),
    );
    let toggle = |label, on, change: fn(bool) -> SettingsMsg| {
        switch(
            ctx,
            label,
            on,
            SwitchState::Enabled(Box::new(move |value| msg(change(value)))),
        )
    };
    column![
        section(
            ctx,
            "Appearance",
            column![
                field(ctx, "Theme", "Follow the desktop or pick one", theme),
                field(
                    ctx,
                    "Accent colour",
                    "Buttons, focus and highlights",
                    accents
                ),
            ]
            .spacing(ctx.space(Spacing::Sm))
        ),
        section(
            ctx,
            "Text",
            column![
                field(
                    ctx,
                    "Interface font size",
                    "Transcript, sidebar and menus",
                    stepper(
                        ctx,
                        "interface font size",
                        s.ui_font,
                        1.0,
                        UI_RANGE,
                        SettingsMsg::UiFont
                    )
                ),
                field(
                    ctx,
                    "Code font size",
                    "Code, diffs and tool output",
                    stepper(
                        ctx,
                        "code font size",
                        s.code_font,
                        0.5,
                        CODE_RANGE,
                        SettingsMsg::CodeFont
                    )
                ),
            ]
            .spacing(ctx.space(Spacing::Sm))
        ),
        section(
            ctx,
            "Layout",
            field(
                ctx,
                "Sidebar width",
                "Width of the session list",
                stepper(
                    ctx,
                    "sidebar width",
                    s.sidebar_width,
                    4.0,
                    SIDEBAR_RANGE,
                    SettingsMsg::Sidebar
                )
            )
        ),
        section(
            ctx,
            "Motion",
            toggle("Reduce motion", s.reduce_motion, SettingsMsg::Reduce)
        ),
        section(
            ctx,
            "Notifications",
            field(
                ctx,
                "Desktop notifications",
                "Approvals, finished and failed turns",
                desktop
            )
        ),
    ]
    .spacing(ctx.space(Spacing::Lg))
    .into()
}

/// Displays the settings layer using the current fade and keyboard scope.
pub(crate) fn view<'a>(
    modal: &Modal,
    settings: Settings,
    undo_token: Option<crate::app::UndoToken>,
    ctx: Ctx,
) -> Element<'a, Message> {
    let ctx = ctx.with_look(ctx.look.faded(modal.fade.value_at(ctx.now, standard)));
    let close = msg(SettingsMsg::Close);
    let mut actions = vec![Action::new(
        "Reset to defaults",
        ActionKind::Secondary,
        ActionState::Enabled(msg(SettingsMsg::Reset)),
    )];
    if let Some(token) = undo_token {
        actions.push(Action::new(
            "Undo",
            ActionKind::Secondary,
            ActionState::Enabled(Message::Undo(token)),
        ));
    }
    Panel::new(
        ctx,
        "Settings",
        ModalSize::Medium,
        body(ctx, settings),
        actions,
        Some(close),
    )
    .into()
}
