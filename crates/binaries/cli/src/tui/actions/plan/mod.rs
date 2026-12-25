//! The question about a waiting plan, its answers, and `/context`.
use crate::prelude::*;

use client_present::{PlanChoice, plan_status};
use client_runtime::ClientSnapshot;
use client_state::re_exports::{DeviceId, TurnId};
use client_state::view::{
    DeviceInfoView, Intent, IntentReply, Mutation, PlanDecision, PlanOutcome, PlanRefusal,
    PlanView, Q, ReadRequest, SessionView, Target,
};
use id_base::PlanId;
use tui_inline::{PlanRequest, put_aside};

use super::super::render::RenderMsg;
use super::Ui;
use crate::approval::{other_device, plan_refusal_text};
use crate::output;

/// Follows a plan that was put aside.
const REOPEN: &str = "Type /plan answer to choose again.";

impl Ui<'_> {
    /// What to ask about now, and notes that it was asked.
    pub(in crate::tui) fn plan_request(
        &mut self,
        view: &SessionView,
        snapshot: &ClientSnapshot,
    ) -> Option<PlanRequest> {
        let master = self.master;
        let request = PlanRequest::of(view, self.reopened, |plan| {
            let target = Target::Plan(Q::new(master, plan));
            snapshot
                .pending_for(target)
                .map(|pending| pending.state.clone())
        })?;
        if self.asked != Some(request.plan()) {
            self.asked = Some(request.plan());
            // Names the device that answers first; a failed read leaves it unnamed.
            let read = Intent::Read(ReadRequest::ListDevices(master));
            match self.client.handle().intent(read) {
                Ok(_) | Err(_) => {}
            }
        }
        Some(request)
    }

    /// The paired devices as last read.
    pub(super) fn devices(&self) -> Vec<DeviceInfoView> {
        let read = ReadRequest::ListDevices(self.master);
        let listed = self.client.handle().snapshot().remote(&read).value;
        match listed.as_deref() {
            Some(IntentReply::Devices(rows)) => rows.clone(),
            _ => Vec::new(),
        }
    }

    pub(super) async fn answer_plan(
        &mut self,
        plan: PlanId,
        leaf: TurnId,
        choice: PlanChoice,
        note: &str,
    ) -> Result<(), Error> {
        let answer = Mutation::RespondPlan {
            session: self.session,
            plan,
            expected_leaf: leaf,
            answer: choice.answer(note),
        };
        self.intent(Intent::Mutate(answer)).await
    }

    /// Says why an answer was not taken; the plan is still asked about when it waits.
    pub(in crate::tui) async fn plan_refused(&mut self, refusal: PlanRefusal) -> Result<(), Error> {
        let own = self.client.own_device(self.master);
        self.send(RenderMsg::Notice(refusal_text(
            refusal,
            own,
            &self.devices(),
        )))
        .await
    }

    /// Reports a decision on the plan that was asked about.
    pub(in crate::tui) async fn plan_decided(&mut self, plan: PlanId) -> Result<(), Error> {
        if self.asked != Some(plan) {
            return Ok(());
        }
        let snapshot = self.client.handle().snapshot();
        let own = self.client.own_device(self.master);
        let text = snapshot
            .session(self.session)
            .and_then(|view| decided_text(view, view.plans.get(plan)?, own, &self.devices()));
        self.asked = None;
        self.reopened = None;
        match text {
            Some(text) => self.send(RenderMsg::Notice(text)).await,
            None => Ok(()),
        }
    }

    /// `/plan answer`: asks about the last plan again, or says why not.
    pub(super) async fn reopen_plan(&mut self) -> Result<(), Error> {
        let snapshot = self.client.handle().snapshot();
        let view = snapshot.session(self.session);
        if let Some(plan) = view.and_then(|view| put_aside(view)) {
            self.reopened = Some(plan.id);
        } else if view.is_none_or(|view| client_present::plan_waiting(view).is_none()) {
            let text = String::from("No plan to answer here. /plan makes one first.");
            return self.send(RenderMsg::Notice(text)).await;
        }
        self.paint().await?;
        self.send(RenderMsg::FocusPlan).await
    }

    /// `/context`: how much of the model's space is used and by what.
    pub(super) async fn context_details(&mut self) -> Result<(), Error> {
        let snapshot = self.client.handle().snapshot();
        let view = snapshot.session(self.session).map(AsRef::as_ref);
        let usage = view.and_then(SessionView::context_usage);
        for line in output::context_lines(usage, view) {
            self.send(RenderMsg::Notice(line)).await?;
        }
        Ok(())
    }
}

/// Why an answer was not taken and what to do.
pub(crate) fn refusal_text(
    refusal: PlanRefusal,
    own: Option<DeviceId>,
    listed: &[DeviceInfoView],
) -> String {
    let text = plan_refusal_text(refusal, own, listed);
    match refusal {
        PlanRefusal::Decided {
            outcome: PlanOutcome::Rejected,
            ..
        } => format!("{text} {REOPEN}"),
        PlanRefusal::Decided { .. }
        | PlanRefusal::Superseded
        | PlanRefusal::LeafMoved
        | PlanRefusal::TurnRunning
        | PlanRefusal::LaneNotEmpty => text,
    }
}

/// What to say about a decision. Work started here speaks for itself.
pub(crate) fn decided_text(
    view: &SessionView,
    plan: &PlanView,
    own: Option<DeviceId>,
    listed: &[DeviceInfoView],
) -> Option<String> {
    let decision = plan.decision?;
    let other = other_device(Some(decision.by), own, listed);
    let status = plan_status(view, plan, other.as_deref());
    match decision.decision {
        PlanDecision::Rejected => Some(format!("{status}. {REOPEN}")),
        PlanDecision::Accepted { .. } => other.is_some().then_some(status),
    }
}
