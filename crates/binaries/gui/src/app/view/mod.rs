//! The root view: sidebar, top bar, dock, status bar and overlays.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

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
use crate::ui::{Look, MEDIUM, SizeClass};

use super::layers::gate;
use super::{App, CommandId, Layer, Message, pane_icon};

/// What a placeholder pane says.
const fn placeholder(pane: Pane) -> &'static str {
    match pane {
        Pane::Conversation | Pane::Activity | Pane::Queue => "",
        Pane::Changes => "Diffs from tool runs appear here.",
        Pane::Editor | Pane::Terminal => "Not available yet.",
    }
}

impl App {
    fn top_bar(&self, l: Look) -> Element<'_, Message> {
        use iced::widget::tooltip::Position::Bottom;
        let p = l.pal;
        let mut left = row![].spacing(8).align_y(Center);
        if !self.sidebar || SizeClass::of(self.viewport) == SizeClass::Compact {
            left = left.push(self.command_icon(CommandId::ToggleSidebar, l, 16.0, false, Bottom));
        }
        if let Some(row) = self.active.and_then(|id| self.model.row(id)) {
            if let Some(project) = self.model.project_of(row) {
                left = left
                    .push(l.label(project.name.as_str(), 13.0, p.muted))
                    .push(icon(Icon::ChevronRight, 12.0, p.faint));
            }
            let title = crate::labels::with_master(
                &self.model,
                row.id.master(),
                crate::labels::session_label(&self.model, row, false),
            );
            left = left.push(l.label(title, 13.0, p.text).font(MEDIUM));
        }
        let mut right = row![].spacing(2).align_y(Center);
        if let Some(badge) = approvals::badge(self, l) {
            right = right.push(badge);
        }
        for pane in [Pane::Conversation, Pane::Queue, Pane::Activity] {
            right = right.push(self.command_icon(
                CommandId::TogglePane(pane),
                l,
                16.0,
                self.vis(pane),
                Bottom,
            ));
        }
        right = right.push(self.command_icon(CommandId::PaneMenu, l, 16.0, false, Bottom));
        let bar = row![
            left,
            Space::new().width(Fill),
            container(palette::hint(l)).width(Fill).max_width(320),
            Space::new().width(Fill),
            right
        ]
        .spacing(8)
        .align_y(Center);
        container(bar)
            .padding([6, 12])
            .height(44)
            .width(Fill)
            .into()
    }

    fn status_bar(&self, l: Look) -> Element<'_, Message> {
        let p = l.pal;
        let transcript = self.active.and_then(|id| self.model.transcript(id));
        let status = transcript.map_or_else(String::new, |v| {
            client_present::session_status(v.status).headline(client_present::Case::Lower)
        });
        let branch = transcript
            .and_then(|v| v.workspace.as_ref())
            .map_or_else(String::new, |w| w.branch.clone());
        let mut bar = row![].spacing(10).align_y(Center);
        if !branch.is_empty() {
            bar = bar
                .push(icon(Icon::Branch, 12.0, p.muted))
                .push(l.mono(branch, 11.0, p.muted));
        }
        bar = bar
            .push(Space::new().width(Fill))
            .push(l.mono(status, 11.0, p.faint));
        container(bar)
            .padding([0, 14])
            .height(26)
            .center_y(26)
            .into()
    }

    fn pane(&self, l: Look, pane: Pane) -> Element<'_, Message> {
        let p = l.pal;
        let body: Element<'_, Message> = match pane {
            Pane::Conversation => conversation::view(self, l),
            Pane::Activity => approvals::list(self, l),
            Pane::Queue => queue::view(self, l),
            other => container(l.label(placeholder(other), 13.0, p.faint))
                .center(Fill)
                .into(),
        };
        let mut title = row![
            icon(pane_icon(pane), 14.0, p.muted),
            l.label(pane.title(), 12.5, p.text).font(MEDIUM),
            Space::new().width(Fill),
        ]
        .spacing(8)
        .align_y(Center);
        let bottom = iced::widget::tooltip::Position::Bottom;
        title =
            title.push(self.command_icon(CommandId::MaximizePane(pane), l, 13.0, false, bottom));
        if self.visible_count() > 1 {
            title =
                title.push(self.command_icon(CommandId::TogglePane(pane), l, 13.0, false, bottom));
        }
        let title = container(title).padding([0, 10]).height(36).center_y(36);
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
        let l = ctx.look;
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
            .with_active(self.active_pane);
        let shell_input = self.layers.inline().is_none();
        let main = column![
            gate(super::notices::view(self, l), shell_input),
            gate(self.top_bar(l), shell_input),
            container(grid).padding([0, 8]).height(Fill),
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
        if let Some(toasts) = notify::view(self, l) {
            layers.push(super::layers::gate(toasts, base_active && shell_input));
        }
        layers.extend(self.layers.iter().filter_map(|layer| {
            let view = match layer {
                Layer::Palette(_) => Some(palette::view(self, ctx)),
                Layer::Settings(modal) => Some(settings::view(modal, self.settings, l)),
                Layer::Rekey(rekey) => Some(crate::profiles::rekey_view(self, l, rekey)),
                Layer::Profiles(form) => crate::profiles::view(self, l, form),
                Layer::Projects(_) => crate::projects::dialog_view(self, l),
                Layer::Wizard(_) => crate::projects::wizard::view(self, l),
                Layer::Device(_) => crate::connection::device_view(self, l),
                Layer::Masters => Some(connection::view(self, l)),
                Layer::ConnectForm(form) => Some(connection::add_view(self, l, form)),
                Layer::DeviceRename(edit) => Some(connection::device_rename_view(l, edit)),
                Layer::ProjectRename(edit) => Some(crate::projects::rename_view(l, edit)),
                Layer::RevokeDevice(device) => Some(connection::revoke_view(self, l, **device)),
                Layer::RemoveMaster(ask) => Some(connection::remove_view(self, l, **ask)),
                Layer::Setup(_) => Some(crate::onboarding::view(self, l)),
                Layer::Choices(menu) => self
                    .layers
                    .id_of(layer)
                    .map(|id| super::layers::choices_view(menu, id, l)),
                Layer::Confirmation(confirm) => {
                    Some(super::layers::confirm_view(self, **confirm, l))
                }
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
            view.map(|view| super::layers::gate(view, active))
        }));
        stack(layers).into()
    }
}
