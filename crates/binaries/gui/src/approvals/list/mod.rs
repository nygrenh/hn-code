//! The top bar badge and the Activity pane: approvals waiting on any master.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{AttentionEntry, AttentionState};
use iced::widget::{Space, button, column, container, row, scrollable, text};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::dock::Pane;
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::{Look, MEDIUM, MONO};

/// The badge text for `n` waiting approvals.
pub(crate) fn badge_text(n: usize) -> String {
    if n == 1 {
        "1 approval".to_owned()
    } else {
        format!("{n} approvals")
    }
}

/// The waiting-approvals badge; opens the list. `None` when nothing waits.
pub(crate) fn badge(app: &App, l: Look) -> Option<Element<'_, Message>> {
    let p = l.pal;
    let n = super::count(&app.model);
    if n == 0 {
        return None;
    }
    let b = button(
        row![
            icon(Icon::Alert, 13.0, p.amber),
            l.label(badge_text(n), 12.0, p.amber)
        ]
        .spacing(6)
        .align_y(Center),
    )
    .padding([3, 10])
    .style(theme::ghost(p, false, 100.0))
    .on_press(crate::app::CommandId::FocusPane(Pane::Activity).press());
    Some(l.tip(
        b,
        "Show waiting approvals",
        None,
        iced::widget::tooltip::Position::Bottom,
    ))
}

fn entry<'a>(app: &'a App, l: Look, e: &'a AttentionEntry) -> Option<Element<'a, Message>> {
    let p = l.pal;
    let (headline, detail) = match &e.state {
        AttentionState::AwaitingApproval {
            tool, args_preview, ..
        } => (tool.as_str(), Some(args_preview.clone())),
        AttentionState::TurnFailed { class, .. } => (
            "Work failed",
            Some(crate::errors::human_turn_failure(*class)),
        ),
        AttentionState::Interrupted { effects, .. } => {
            let detail = Some(crate::errors::wording_text(client_present::effects(
                *effects,
            )));
            ("Work was interrupted", detail)
        }
        AttentionState::TurnFinished { .. } => ("Work finished", None),
        AttentionState::None => return None,
        AttentionState::Unknown(_) => (
            "Session update needs attention",
            Some("Update hn-code to read the reported state".into()),
        ),
    };
    let title = app.model.row(e.session).map_or_else(
        || "Untitled session".to_owned(),
        |r| crate::labels::session_label(&app.model, r, true),
    );
    let mut head = row![
        icon(Icon::Alert, 13.0, p.amber),
        l.label(headline, 13.0, p.text).font(MEDIUM),
        Space::new().width(Fill),
        l.label(title, 12.0, p.muted),
    ]
    .spacing(8)
    .align_y(Center);
    if app.model.masters.len() > 1 {
        head = head.push(l.label(
            crate::labels::master_label(&app.model, e.session.master()),
            11.5,
            p.faint,
        ));
    }
    let mut body = column![head].spacing(4);
    if let Some(detail) = detail {
        body = body.push(
            text(detail)
                .font(MONO)
                .size(l.code(11.5))
                .color(p.faint)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    Some(
        button(body)
            .width(Fill)
            .padding([8, 10])
            .style(theme::ghost(p, false, theme::R_MD))
            .on_press(Message::SelectSession(e.session))
            .into(),
    )
}

/// The Activity pane body.
pub(crate) fn list<'a>(app: &'a App, l: Look) -> Element<'a, Message> {
    let p = l.pal;
    let rows: Vec<_> = app
        .model
        .attention
        .entries
        .iter()
        .filter_map(|e| entry(app, l, e))
        .collect();
    if rows.is_empty() {
        return container(l.label("Nothing needs your attention.", 13.0, p.faint))
            .center(Fill)
            .into();
    }
    scrollable(column(rows).spacing(4).padding(10))
        .style(theme::scrollbar(p))
        .height(Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    use super::*;

    #[test]
    fn cleared_attention_is_filtered_but_unknown_attention_is_visible() {
        let model = crate::demo::model().unwrap();
        let app = App::new(model, crate::persist::UiState::default(), true, None);
        let session = app.active.unwrap();
        let project = *app.model.list.projects.first().unwrap().id.id();
        let mut item = AttentionEntry {
            session,
            project,
            seq: 1,
            at: client_state::re_exports::Timestamp::now().unwrap(),
            state: AttentionState::None,
            resolved: None,
        };
        assert!(entry(&app, app.look(), &item).is_none());
        item.state = AttentionState::Unknown(27);
        assert!(entry(&app, app.look(), &item).is_some());
    }
}
