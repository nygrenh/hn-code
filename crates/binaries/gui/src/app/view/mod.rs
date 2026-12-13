//! The root view: sidebar, top bar, dock, status bar and overlays.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use iced::widget::{Space, button, column, container, row, stack};
use iced::{Center, Element, Fill};

use crate::anim::reveal;
use crate::approvals;
use crate::connection;
use crate::conversation;
use crate::dock::{Dock, DockView, Handlers, Pane, Panes};
use crate::icons::{Icon, icon};
use crate::notify;
use crate::palette;
use crate::queue;
use crate::settings;
use crate::sidebar;
use crate::theme;
use crate::ui::{Ctx, MEDIUM, SizeClass};

use super::layers::gate;
use super::{App, CommandId, Layer, Message};

const PANE_TITLE_HEIGHT: f32 = 44.0;
const DOCK_TAB_HEIGHT: f32 = 34.0;
const TAB_LABEL_SIZE: f32 = 12.0;

/// What a placeholder pane says.
const fn placeholder(pane: Pane) -> &'static str {
    match pane {
        Pane::Conversation | Pane::Activity | Pane::Queue => "",
        Pane::Changes | Pane::Editor | Pane::Terminal => match pane.coming_soon() {
            Some(wording) => wording,
            None => "",
        },
    }
}

impl App {
    fn top_bar(&self, l: Ctx) -> Element<'_, Message> {
        use crate::ui::TipPosition::Bottom;
        let title =
            self.active
                .and_then(|id| self.model.row(id))
                .map_or_else(String::new, |active| {
                    let session = crate::labels::session_label(&self.model, active, false);
                    let human = self
                        .model
                        .project_of(active)
                        .map_or(session.clone(), |project| {
                            format!(
                                "{} · {session}",
                                client_present::project_name(&project.name)
                            )
                        });
                    crate::labels::with_master(&self.model, active.id.master(), human)
                });
        let mut actions = Vec::new();
        if !self.sidebar || l.size == SizeClass::Compact {
            actions.push(self.command_action(CommandId::ToggleSidebar, false, Bottom));
        }
        actions.extend([
            self.command_action(CommandId::Palette, false, Bottom),
            self.command_action(CommandId::PaneMenu, false, Bottom),
        ]);
        actions.extend(approvals::badge(self));
        actions.extend(
            [Pane::Conversation, Pane::Queue, Pane::Activity].map(|pane| {
                self.command_action(CommandId::TogglePane(pane), self.vis(pane), Bottom)
            }),
        );
        container(crate::ui::ActionBar::new(
            l,
            crate::ui::Line::new(l, title).font(MEDIUM),
            actions,
        ))
        .padding(iced::padding::horizontal(Spacing::Md.pixels()))
        .height(44)
        .center_y(44)
        .width(Fill)
        .into()
    }

    fn status_bar(&self, l: Ctx) -> Element<'_, Message> {
        let p = l.pal;
        let transcript = self.active.and_then(|id| self.model.transcript(id));
        let status = transcript.map_or_else(String::new, |v| {
            client_present::session_status(v.status).headline(client_present::Case::Lower)
        });
        let branch = transcript
            .and_then(|v| v.workspace.as_ref())
            .map_or_else(String::new, |w| w.branch.clone());
        let mut bar = row![].spacing(Spacing::Md.pixels()).align_y(Center);
        if !branch.is_empty() {
            bar = bar
                .push(icon(Icon::Branch, 12.0, p.muted))
                .push(l.mono(branch, 11.0, p.muted));
        }
        bar = bar
            .push(Space::new().width(Fill))
            .push(l.mono(status, 11.0, p.faint));
        container(bar)
            .padding(iced::padding::horizontal(Spacing::Lg.pixels()))
            .height(26)
            .center_y(26)
            .into()
    }

    fn pane(&self, l: Ctx, pane: Pane) -> Element<'_, Message> {
        let p = l.pal;
        let body: Element<'_, Message> = match pane {
            Pane::Conversation => conversation::view(self, l),
            Pane::Activity => approvals::list(self, l),
            Pane::Queue => queue::view(self, l),
            other => container(crate::ui::para(l, placeholder(other), 13.0, p.muted))
                .padding(Spacing::Md.pixels())
                .center(Fill)
                .into(),
        };
        let bottom = crate::ui::TipPosition::Bottom;
        let mut actions = vec![self.command_action(CommandId::MaximizePane(pane), false, bottom)];
        if self.visible_count() > 1 {
            actions.push(self.command_action(CommandId::TogglePane(pane), false, bottom));
        }
        let title = crate::ui::ActionBar::new(
            l,
            crate::ui::Line::new(l, pane.title()).font(MEDIUM),
            actions,
        );
        let title = container(title)
            .padding(iced::padding::horizontal(Spacing::Md.pixels()))
            .height(PANE_TITLE_HEIGHT)
            .center_y(PANE_TITLE_HEIGHT);
        let frame = column![
            gate(title.into(), self.layers.inline().is_none()),
            container(Space::new())
                .width(Fill)
                .height(1)
                .style(theme::flat(p.border)),
            gate(body, self.layers.pane_input(pane))
        ];
        container(frame)
            .width(Fill)
            .height(Fill)
            .clip(true)
            .style(move |_| container::Style {
                background: Some(p.bg.into()),
                border: iced::Border {
                    color: p.border,
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..Default::default()
            })
            .into()
    }

    /// The whole window.
    pub(crate) fn view(&self) -> Element<'_, Message> {
        let ctx = self.view_ctx();
        let l = ctx;
        let p = l.pal;
        let view = DockView {
            tree: self.layout.clone(),
            version: self.layout_version,
            shown: self.visible(),
            accent: p.accent,
        };
        let handlers = Handlers {
            resize: Box::new(Message::Resize),
            drop: Box::new(Message::DropPane),
            activate: Box::new(Message::Activate),
        };
        let grid = Dock::new(view, Panes::from_fn(|k| self.pane(l, k)), handlers)
            .with_active(self.active_pane)
            .with_metrics(
                Spacing::Sm.pixels(),
                PANE_TITLE_HEIGHT,
                DOCK_TAB_HEIGHT,
                l.ui(TAB_LABEL_SIZE),
            )
            .with_tabs(Panes::from_fn(|pane| {
                crate::ui::Line::new(l, pane.title())
                    .size(TAB_LABEL_SIZE)
                    .width(Fill)
                    .into()
            }));
        let shell_input = self.layers.inline().is_none();
        let main = column![
            gate(super::notices::view(self, l), shell_input),
            gate(self.top_bar(l), shell_input),
            container(grid)
                .padding(iced::padding::horizontal(Spacing::Md.pixels()))
                .height(Fill),
            notify::view(self, l).map(|view| gate(view, shell_input)),
            gate(self.status_bar(l), shell_input)
        ];
        let main = container(main)
            .width(Fill)
            .height(Fill)
            .style(theme::flat(p.sidebar));
        let side = row![
            gate(sidebar::view(self, l), self.layers.sidebar_input()),
            container(Space::new())
                .width(1)
                .height(Fill)
                .style(theme::flat(p.border)),
        ];
        let show_inline = self.sidebar && ctx.size != SizeClass::Compact;
        let content = row![reveal(side, show_inline, l.reduce).horizontal(), main];
        let base_active = self.layers.active_frame(None);
        let mut layers = vec![super::layers::gate(content.into(), base_active)];
        layers.extend(self.layers.iter().filter_map(|layer| {
            let view = match layer {
                Layer::Palette(_) => Some(palette::view(self, ctx)),
                Layer::Settings(modal) => Some(settings::view(
                    modal,
                    self.settings,
                    self.undo
                        .as_ref()
                        .filter(|undo| undo.active(l.now))
                        .map(|undo| undo.token),
                    l,
                )),
                Layer::Profiles(form) => self
                    .layers
                    .id_of(layer)
                    .and_then(|id| crate::profiles::view(self, l, id, form)),
                Layer::Projects(_) => crate::projects::dialog_view(self, l),
                Layer::Wizard(wizard) => self
                    .layers
                    .id_of(layer)
                    .map(|id| crate::projects::wizard::view(self, l, id, wizard)),
                Layer::Device(wizard) => self
                    .layers
                    .id_of(layer)
                    .map(|id| crate::connection::device_view(self, l, id, wizard)),
                Layer::Masters => Some(connection::view(self, l)),
                Layer::ConnectForm(form) => self
                    .layers
                    .id_of(layer)
                    .map(|id| connection::add_view(self, l, id, form)),
                Layer::DeviceRename(edit) => self
                    .layers
                    .id_of(layer)
                    .map(|id| connection::device_rename_view(self, l, id, edit)),
                Layer::ProjectRename(edit) => Some(crate::projects::rename_view(l, edit)),
                Layer::RevokeDevice(device) => self
                    .layers
                    .id_of(layer)
                    .map(|id| connection::revoke_view(self, l, id, **device)),
                Layer::RemoveMaster(ask) => self
                    .layers
                    .id_of(layer)
                    .map(|id| connection::remove_view(self, l, id, **ask)),
                Layer::Setup => self
                    .layers
                    .id_of(layer)
                    .map(|id| crate::onboarding::view(self, l, id)),
                Layer::Choices(menu) => self
                    .layers
                    .id_of(layer)
                    .map(|id| super::layers::choices_view(menu, id, l)),
                Layer::Confirmation(confirm) => self
                    .layers
                    .id_of(layer)
                    .map(|id| super::layers::confirm_view(self, id, **confirm, l)),
                Layer::CloseConsent(prompt) => Some(super::close::view(
                    **prompt,
                    self.close_shutdown_failed(),
                    self.close_save_failed(),
                    l,
                )),
                Layer::Sidebar => Some(
                    container(sidebar::view(self, l))
                        .width(Fill)
                        .height(Fill)
                        .style(theme::flat(theme::alpha(p.bg, 0.45)))
                        .into(),
                ),
                Layer::SessionMenu(_)
                | Layer::SessionRename(_)
                | Layer::DeleteSession(_)
                | Layer::Resend(_)
                | Layer::QueueEdit(_)
                | Layer::ApprovalEditor(_) => None,
            };
            let active = self.layers.active_frame(Some(layer));
            view.map(|view| super::layers::mounted_gate(view, active, self.layers.id_of(layer)))
        }));
        stack(layers).into()
    }
}

#[cfg(test)]
mod placeholder_tests {
    use crate::dock::Pane;
    use crate::prelude::*;

    use super::placeholder;

    #[test]
    fn unfinished_pane_content_uses_coming_soon_explanations() {
        for pane in [Pane::Changes, Pane::Editor, Pane::Terminal] {
            assert_eq!(placeholder(pane), pane.coming_soon().unwrap());
        }
    }
}
