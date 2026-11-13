//! The session worktree and workspace-lane actions (kinds 0x0300-0x03FF).
use crate::prelude::*;

use std::sync::Arc;

use event_log::EncodedRecord;
use event_records::{WorkspaceActionFinished, WorkspaceActionStarted, WorkspacePrepared};

use super::super::SessionModel;
use crate::view::{
    Effects, FailureClass, IntegrityFailure, LiveOutput, SessionChange, WorkspaceAction,
    WorkspaceActionResult, WorkspaceActionState, WorkspaceActionView, WorkspaceOutcome,
    WorkspaceView,
};
use crate::wire::events::{actor_view, blob_view, diff_view};

impl SessionModel {
    pub(super) fn workspace_prepared(
        &mut self,
        record: &EncodedRecord,
        body: WorkspacePrepared,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        if self.view.workspace.is_some() || self.view.project != Some(body.project_id) {
            return Err(Self::invalid(header.seq().get()));
        }
        self.view.workspace = Some(WorkspaceView {
            project: body.project_id,
            branch: body.branch.into_string(),
            base_revision: body.base_revision.as_str().to_owned(),
            prepared_at: header.occurred_at(),
        });
        changes.push(SessionChange::WorkspacePrepared);
        Ok(())
    }

    pub(super) fn workspace_action_started(
        &mut self,
        record: &EncodedRecord,
        body: WorkspaceActionStarted,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        if self.action_index.contains_key(&body.item_id) {
            return Err(Self::invalid(header.seq().get()));
        }
        self.action_index
            .insert(body.item_id, self.view.workspace_actions.len());
        self.view
            .workspace_actions
            .push(Arc::new(WorkspaceActionView {
                item: body.item_id,
                action: WorkspaceAction::from_code(body.action.code()),
                attempt: body.attempt_id,
                summary: body.summary.into_string(),
                started_by: actor_view(header.actor()),
                started_at: header.occurred_at(),
                state: WorkspaceActionState::Running(LiveOutput::default()),
            }));
        changes.push(SessionChange::WorkspaceActionStarted(body.item_id));
        Ok(())
    }

    pub(super) fn workspace_action_finished(
        &mut self,
        record: &EncodedRecord,
        body: WorkspaceActionFinished,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let seq = header.seq().get();
        let outcome = WorkspaceOutcome::from_code(body.outcome.code());
        let action = self
            .action_index
            .get(&body.item_id)
            .and_then(|index| self.view.workspace_actions.get_mut(*index))
            .map(Arc::make_mut)
            .ok_or_else(|| Self::invalid(seq))?;
        if action.action.code() != body.action.code()
            || !matches!(action.state, WorkspaceActionState::Running(_))
        {
            return Err(Self::invalid(seq));
        }
        action.state = WorkspaceActionState::Finished(WorkspaceActionResult {
            outcome,
            failure_class: body
                .failure_class
                .map(|class| FailureClass::from_code(class.code())),
            exit_code: body.exit_code,
            revision_before: body.revision_before.map(|rev| rev.as_str().to_owned()),
            revision_after: body.revision_after.map(|rev| rev.as_str().to_owned()),
            output: body.output.map(blob_view),
            output_preview: body.output_preview.into_string(),
            diff: body.diff.map(diff_view),
            duration_ms: body.duration_ms,
            effects: body
                .effects
                .map(|effects| Effects::from_code(effects.code())),
            at: header.occurred_at(),
        });
        changes.push(SessionChange::WorkspaceActionFinished {
            item: body.item_id,
            outcome,
        });
        Ok(())
    }
}
