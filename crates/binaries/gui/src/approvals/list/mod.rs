//! The top bar badge and the Activity pane: approvals waiting on any master.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use client_state::view::{AttentionEntry, AttentionState};
use iced::widget::{column, container};
use iced::{Element, Fill};

use crate::app::{App, Message};
use crate::dock::Pane;
use crate::icons::Icon;
use crate::ui::{Action, ActionKind, ActionState, Ctx, ListRow, Tip};

/// The badge text for `n` waiting approvals.
pub(crate) fn badge_text(n: usize) -> String {
    if n == 1 {
        "1 approval".to_owned()
    } else {
        format!("{n} approvals")
    }
}

/// The waiting-approvals badge; opens the list. `None` when nothing waits.
pub(crate) fn badge(app: &App) -> Option<Action> {
    let n = super::count(&app.model);
    if n == 0 {
        return None;
    }
    let wording = badge_text(n);
    let command = crate::app::CommandId::FocusPane(Pane::Activity);
    Some(
        Action::new(
            wording,
            ActionKind::Ghost,
            ActionState::Enabled(command.press()),
        )
        .icon(Icon::Alert)
        .tip(Tip::new("Open Activity")),
    )
}

fn entry<'a>(app: &'a App, l: Ctx, e: &'a AttentionEntry) -> Option<Element<'a, Message>> {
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
    let title = crate::labels::with_master(&app.model, e.session.master(), title);
    let open = Action::new(
        "Open session",
        ActionKind::Secondary,
        ActionState::Enabled(Message::SelectSession(e.session)),
    )
    .id(format!(
        "attention-open:{}:{}",
        e.session.master(),
        e.session.id()
    ));
    Some(
        ListRow::new(l, title, [open])
            .status(headline, p.amber)
            .meta(detail.unwrap_or_default())
            .into(),
    )
}

/// The Activity pane body.
pub(crate) fn list<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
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
    crate::ui::Scroll::new(
        l,
        column(rows)
            .spacing(Spacing::Sm.pixels())
            .padding(Spacing::Md.pixels()),
    )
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
        assert!(entry(&app, app.view_ctx(), &item).is_none());
        item.state = AttentionState::Unknown(27);
        assert!(entry(&app, app.view_ctx(), &item).is_some());
    }
}
