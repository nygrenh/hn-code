//! The root view: sidebar, top bar, dock, status bar and overlays.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::{Control, HAIRLINE, Radius};

use crate::theme::IconSize;

use crate::theme::Type;

use crate::ui::Spacing;

use iced::widget::{Space, button, column, container, row, stack};
use iced::{Center, Element, Fill};

use crate::anim::reveal;
use crate::approvals;
use crate::connection;
use crate::conversation;
use crate::dock::{Dock, DockView, Handlers, Pane, Panes};
use crate::icons::{Icon, icon};
use crate::palette;
use crate::queue;
use crate::settings;
use crate::sidebar;
use crate::theme;
use crate::ui::{Ctx, MEDIUM, SizeClass};

use super::layers::gate;
use super::{App, CommandId, Layer, Message};

/// Shown while effects are turned down.
pub(crate) const SLOW_NOTE: &str = "Animations are off while the window is running slowly";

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
    pub(crate) fn top_bar(&self, l: Ctx) -> Element<'_, Message> {
        use crate::ui::TipPosition::Bottom;
        let active = self.active.and_then(|id| self.model.row(id));
        let title = active.map_or_else(String::new, |row| {
            let session = crate::labels::session_label(&self.model, row, false);
            crate::labels::with_master(&self.model, row.id.master(), session)
        });
        let path = active
            .and_then(|row| self.model.project_of(row))
            .map(|project| crate::folder_pick::shorten(std::path::Path::new(&project.repo_path)));
        let mut actions = Vec::new();
        let compact = l.size == SizeClass::Compact;
        if !self.sidebar || compact {
            actions.push(self.command_action(CommandId::ToggleSidebar, false, Bottom));
        }
        actions.extend([
            self.command_action(CommandId::Palette, false, Bottom),
            self.command_action(CommandId::PaneMenu, false, Bottom),
        ]);
        actions.extend(
            self.active
                .map(|id| self.command_action(CommandId::SessionSettings(id), false, Bottom)),
        );
        actions.extend(
            [Pane::Conversation, Pane::Queue, Pane::Activity].map(|pane| {
                let action = self.command_action(
                    CommandId::TogglePane(pane),
                    self.workbench.is_visible(pane),
                    Bottom,
                );
                match self.pane_count(pane) {
                    Some((n, wording)) => action.count(n, wording),
                    None => action,
                }
            }),
        );
        let mut header = crate::ui::PaneHeader::new(title).actions(actions);
        // The open sidebar carries the logo itself.
        let sidebar_open = if compact {
            self.layers
                .iter()
                .any(|layer| matches!(layer, Layer::Sidebar))
        } else {
            self.sidebar
        };
        if !sidebar_open {
            header = header.leading(self.logo_view(l, Some(client_logo::Cells::COLLAPSED)));
        }
        if let Some(path) = path {
            header = header.subtitle(path);
        }
        header.view(l)
    }

    /// What waits in a closed pane, shown as a count on its toggle.
    pub(crate) fn pane_count(&self, pane: Pane) -> Option<(usize, String)> {
        if self.workbench.is_visible(pane) {
            return None;
        }
        let (n, wording) = match pane {
            Pane::Activity => {
                let approvals = approvals::count(&self.model);
                let plans = crate::plans::count(&self.model);
                let choices = crate::choices::count(&self.model);
                let text = approvals::waiting_text(approvals, plans, choices);
                (approvals + plans + choices, text)
            }
            Pane::Queue => {
                let n = queue::attention(self.model.queue(self.active?)?);
                (n, queue::badge_text(n))
            }
            _ => return None,
        };
        (n > 0).then_some((n, wording))
    }

    /// The one persistent ambient fact for the status line's left side.
    pub(crate) fn ambient_fact(&self) -> Option<String> {
        let held = self.model.snapshot.outbox_write_counts();
        if held.memory_only + held.unavailable + held.failed > 0 {
            return Some("Changes held in memory".to_owned());
        }
        self.active
            .is_some_and(|id| self.model.list.folder_shared(&id))
            .then(|| client_present::folder_shared().headline(client_present::Case::Sentence))
    }

    fn status_bar(&self, l: Ctx) -> Element<'_, Message> {
        let p = l.pal;
        let transcript = self.active.and_then(|id| self.model.transcript(id));
        let status = transcript.map_or_else(String::new, |v| {
            client_present::session_status(v.status).headline(client_present::Case::Lower)
        });
        let mut bar = row![].spacing(l.space(Spacing::Md)).align_y(Center);
        if let Some(note) = self.ambient_fact() {
            bar = bar.push(l.mono(note, Type::Caption, p.amber));
        }
        if self.perf.reduced() {
            bar = bar.push(l.mono(SLOW_NOTE, Type::Caption, p.muted));
        }
        bar = bar
            .push(Space::new().width(Fill))
            .push(l.mono(status, Type::Caption, p.faint));
        container(bar)
            .padding(iced::padding::horizontal(l.space(Spacing::Lg)))
            .height(l.control(Control::Sm))
            .center_y(l.control(Control::Sm))
            .into()
    }

    fn pane(&self, l: Ctx, pane: Pane) -> Element<'_, Message> {
        crate::perf::count(|c| c.panes_built += 1);
        let p = l.pal;
        let body: Element<'_, Message> = match pane {
            Pane::Conversation => conversation::view(self, l),
            Pane::Activity => approvals::list(self, l),
            Pane::Queue => queue::view(self, l),
            other => container(
                column![
                    icon(
                        super::commands::pane_icon(other),
                        l.icon_size(IconSize::Lg),
                        p.faint
                    ),
                    crate::ui::para(l, placeholder(other), Type::Body, p.muted),
                ]
                .spacing(l.space(Spacing::Sm))
                .align_x(Center),
            )
            .padding(l.space(Spacing::Md))
            .center(Fill)
            .into(),
        };
        let bottom = crate::ui::TipPosition::Bottom;
        let mut actions = vec![self.command_action(CommandId::MaximizePane(pane), false, bottom)];
        if self.workbench.visible_count() > 1 {
            actions.push(self.command_action(CommandId::TogglePane(pane), false, bottom));
        }
        let header = crate::ui::PaneHeader::new(pane.title())
            .actions(actions)
            .view(l);
        let frame = column![
            gate(header, self.layers.inline().is_none()),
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
                    width: HAIRLINE,
                    radius: l.radius(Radius::Lg).into(),
                },
                ..Default::default()
            })
            .into()
    }

    /// The whole window.
    pub(crate) fn view(&self) -> Element<'_, Message> {
        crate::perf::count(|c| c.rebuilds += 1);
        let ctx = self.view_ctx();
        if let Some(gallery) = &self.gallery {
            return gallery.view(ctx);
        }
        let l = ctx;
        let p = l.pal;
        let view = DockView {
            tree: self.workbench.shared_tree(),
            version: self.workbench.revision(),
            shown: self.workbench.visible(),
            accent: p.accent,
        };
        let handlers = Handlers {
            resize: Box::new(Message::Resize),
            drop: Box::new(Message::DropPane),
            activate: Box::new(Message::Activate),
        };
        let shown = view.shown;
        let panes = Panes::from_fn(|k| {
            if shown[k] {
                self.pane(l, k)
            } else {
                Space::new().into()
            }
        });
        let grid = Dock::new(view, panes, handlers)
            .with_active(self.workbench.active())
            .with_metrics(
                l.space(Spacing::Sm),
                l.control(Control::Lg),
                l.control(Control::Md),
                l.text_size(Type::Small),
            )
            .with_tabs(Panes::from_fn(|pane| {
                crate::ui::Line::new(l, pane.title())
                    .size(Type::Small)
                    .width(Fill)
                    .into()
            }));
        let shell_input = self.layers.inline().is_none();
        let main = column![
            gate(self.top_bar(l), shell_input),
            container(grid)
                .padding(iced::padding::horizontal(l.space(Spacing::Md)))
                .height(Fill),
            gate(self.status_bar(l), shell_input)
        ];
        let main = container(main)
            .width(Fill)
            .height(Fill)
            .style(theme::flat(p.sidebar));
        let side = row![
            gate(sidebar::view(self, l), self.layers.sidebar_input()),
            container(Space::new())
                .width(HAIRLINE)
                .height(Fill)
                .style(theme::flat(p.border)),
        ];
        let show_inline = self.sidebar && ctx.size != SizeClass::Compact;
        let content: Element<'_, Message> = if self.setup_needed() {
            self.setup_screen(l)
        } else {
            row![reveal(side, show_inline, l.reduce).horizontal(), main].into()
        };
        let base_active = self.layers.active_frame(None);
        let mut layers = vec![super::layers::gate(content, base_active)];
        // Below the modal layers, so dialogs cover the lane.
        layers.extend(super::feedback::lane(self, l).map(|lane| gate(lane, shell_input)));
        layers.extend(self.layers.iter().filter_map(|layer| {
            let view = match layer {
                Layer::Palette(_) => Some(palette::view(self, ctx)),
                Layer::Settings(modal) => Some(settings::view(
                    modal,
                    self.appearance.settings(),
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
                Layer::ConnectForm(_) if self.setup_form_hidden() => None,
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
                Layer::FolderPicker(picker) => self
                    .layers
                    .id_of(layer)
                    .map(|id| crate::folder_pick::view(self, l, id, picker)),
                Layer::NewSession(screen) => {
                    Some(crate::new_session::view(l, &self.new_session_props(screen)))
                }
                Layer::Defaults(screen) => {
                    Some(crate::defaults::view(l, &self.defaults_props(screen)))
                }
                Layer::ModelServer(form) => self
                    .layers
                    .id_of(layer)
                    .map(|id| crate::model_servers::view(l, id, form)),
                Layer::Environment(page) => {
                    Some(crate::environment::view(l, &self.environment_props(page)))
                }
                Layer::Files(page) => Some(crate::files::view(l, page)),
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
        crate::ui::typing(stack(layers))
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
