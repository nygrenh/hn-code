//! The root view: sidebar, top bar, dock, status bar and overlays.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Space, button, column, container, row, stack};
use iced::{Center, Element, Fill};

use crate::anim::reveal;
use crate::connection;
use crate::conversation;
use crate::dock::{Dock, DockView, Handlers, Pane, Panes};
use crate::icons::{Icon, icon};
use crate::notify;
use crate::palette::{self, pane_icon};
use crate::settings;
use crate::sidebar;
use crate::theme;
use crate::ui::{Look, MEDIUM};

use super::{App, Message};

/// What a placeholder pane says.
const fn placeholder(pane: Pane) -> &'static str {
    match pane {
        Pane::Conversation | Pane::Activity => "",
        Pane::Queue => "Queued work for this session appears here once queue lanes are wired.",
        Pane::Changes => "Diffs from tool runs appear here.",
        Pane::Editor | Pane::Terminal => "Not available yet.",
    }
}

impl App {
    fn top_bar(&self, l: Look) -> Element<'_, Message> {
        use iced::widget::tooltip::Position::Bottom;
        let p = l.pal;
        let mut left = row![].spacing(8).align_y(Center);
        if !self.sidebar {
            let show = l.icon_btn(Icon::Sidebar, 16.0, false, Message::ToggleSidebar);
            left = left.push(l.tip(show, "Show sidebar", Some("Ctrl B"), Bottom));
        }
        if let Some(row) = self.active.and_then(|id| self.model.row(id)) {
            if let Some(project) = self.model.project_of(row) {
                left = left
                    .push(l.label(project.name.as_str(), 13.0, p.muted))
                    .push(icon(Icon::ChevronRight, 12.0, p.faint));
            }
            left = left.push(l.label(row.title.as_str(), 13.0, p.text).font(MEDIUM));
        }
        let mut right = row![].spacing(2).align_y(Center);
        if let Some(first) = self.model.awaiting.first() {
            let n = self.model.awaiting.len();
            let text = if n == 1 {
                "1 approval".to_owned()
            } else {
                format!("{n} approvals")
            };
            let badge = button(
                row![
                    icon(Icon::Alert, 13.0, p.amber),
                    l.label(text, 12.0, p.amber)
                ]
                .spacing(6)
                .align_y(Center),
            )
            .padding([3, 10])
            .style(theme::ghost(p, false, 100.0))
            .on_press(Message::SelectSession(first.session));
            right = right.push(l.tip(badge, "Open the oldest waiting approval", None, Bottom));
        }
        for k in Pane::ALL {
            let toggle = l.icon_btn(pane_icon(k), 16.0, self.vis(k), Message::TogglePane(k));
            right = right.push(l.tip(toggle, k.title(), None, Bottom));
        }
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
        let status = transcript.map_or_else(String::new, |v| v.status.to_string());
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
            Pane::Activity => notify::activity(self, l),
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
        let max_icon = if self.maximized == Some(pane) {
            Icon::Columns
        } else {
            Icon::Maximize
        };
        title = title.push(l.icon_btn(max_icon, 13.0, false, Message::PaneMaximize(pane)));
        if self.visible_count() > 1 {
            title = title.push(l.icon_btn(Icon::X, 13.0, false, Message::TogglePane(pane)));
        }
        let title = container(title).padding([0, 10]).height(36).center_y(36);
        let frame = column![
            title,
            container(Space::new())
                .width(Fill)
                .height(1)
                .style(theme::flat(p.border)),
            body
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
        let l = self.look();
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
        let grid = Dock::new(view, Panes::from_fn(|k| self.pane(l, k)), handlers);
        let notice = self.notice.as_ref().map(|text| {
            let close = button(l.label("Dismiss", 12.0, p.amber))
                .padding([2, 8])
                .style(theme::ghost(p, false, theme::R_SM))
                .on_press(Message::DismissNotice);
            container(
                row![
                    l.label(text.as_str(), 13.0, p.amber),
                    Space::new().width(Fill),
                    close
                ]
                .align_y(Center),
            )
            .width(Fill)
            .padding([7, 14])
            .style(theme::flat(theme::alpha(p.amber, 0.18)))
        });
        let main = column![
            notice,
            self.top_bar(l),
            container(grid).padding([0, 8]).height(Fill),
            self.status_bar(l)
        ];
        let main = container(main)
            .width(Fill)
            .height(Fill)
            .style(theme::flat(p.sidebar));
        let side = row![
            sidebar::view(self, l),
            container(Space::new())
                .width(1)
                .height(Fill)
                .style(theme::flat(p.border)),
        ];
        let content: Element<'_, Message> =
            row![reveal(side, self.sidebar, l.reduce).horizontal(), main].into();
        let mut layers = vec![content];
        if self.connection.open {
            layers.push(connection::view(self, l));
        }
        if let Some(modal) = &self.settings_ui {
            layers.push(settings::view(modal, self.settings, l));
        }
        if let Some(toasts) = notify::view(&self.toasts, l) {
            layers.push(toasts);
        }
        if self.palette.is_some() {
            layers.push(palette::view(self, l));
        }
        stack(layers).into()
    }
}
