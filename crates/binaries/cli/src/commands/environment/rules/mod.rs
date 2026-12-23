//! Remembered command rules of a project's sessions that hold only in another environment.
use crate::prelude::*;

use client_state::re_exports::{EnvironmentIdentity, ProjectId};
use client_state::view::{
    IncludeArchived, Intent, IntentReply, Q, ReadRequest, SessionRow, SessionRuleView,
};
use serde_json::{Map, Value, json};

use crate::client::Client;
use crate::commands::sessions::rule_text;
use crate::commands::unexpected;
use crate::output;

/// Most sessions checked, each with one request.
const MAX_SESSIONS: u16 = 50;

/// What was found in the most recent sessions.
pub(super) struct Inactive {
    rows: Vec<Row>,
    checked: usize,
    /// Whether the project has sessions that were not checked.
    more: bool,
}

impl Inactive {
    pub(super) fn json(&self) -> Map<String, Value> {
        let rows: Vec<_> = self.rows.iter().map(Row::json).collect();
        Map::from_iter([
            ("inactive_rules".to_owned(), rows.into()),
            ("sessions_checked".to_owned(), self.checked.into()),
            ("more_sessions".to_owned(), self.more.into()),
        ])
    }

    pub(super) fn print(&self) -> Result<(), Error> {
        for row in &self.rows {
            output::line(&row.text())?;
        }
        if self.more {
            output::note(&format!(
                "Only the {} most recent sessions were checked for command rules.",
                self.checked
            ))?;
        }
        Ok(())
    }
}

/// One rule that does nothing now.
struct Row {
    session: SessionRow,
    rule: SessionRuleView,
    active: Option<EnvironmentIdentity>,
}

impl Row {
    fn json(&self) -> Value {
        json!({
            "session": self.session.id.id().to_string(),
            "id": self.rule.id.to_string(),
            "rule": rule_text(&self.rule),
            "environment": self.rule.environment.map(|identity| identity.to_string()),
        })
    }

    fn text(&self) -> String {
        let why = client_present::inactive_rule(&self.rule, self.active);
        format!(
            "inactive rule {} of session {}: {}",
            rule_text(&self.rule).unwrap_or_else(|| self.rule.tool.clone()),
            self.session.id.id(),
            why.and_then(|why| why.detail).unwrap_or_default()
        )
    }
}

/// Reads the rules of the project's most recent sessions.
pub(super) async fn inactive(
    client: &mut Client,
    project: Q<ProjectId>,
    active: Option<EnvironmentIdentity>,
) -> Result<Inactive, Error> {
    let list = ReadRequest::ListSessions {
        master: project.master(),
        project: Some(*project.id()),
        include_archived: IncludeArchived::No,
        after: None,
        limit: MAX_SESSIONS,
    };
    let IntentReply::Sessions { rows, next } = client.request(Intent::Read(list)).await? else {
        return Err(unexpected());
    };
    let mut found = Inactive {
        rows: Vec::new(),
        checked: rows.len(),
        more: next.is_some(),
    };
    for session in rows {
        if session.unavailable {
            continue;
        }
        let read = Intent::Read(ReadRequest::GetSession(session.id));
        let IntentReply::SessionDetail(detail) = client.request(read).await? else {
            return Err(unexpected());
        };
        found.rows.extend(
            detail
                .allow_rules
                .into_iter()
                .filter(|rule| !rule.applies_in(active))
                .map(|rule| Row {
                    session: session.clone(),
                    rule,
                    active,
                }),
        );
    }
    Ok(found)
}
