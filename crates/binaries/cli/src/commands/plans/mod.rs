//! `hn-code plans show|accept|reject`.
use crate::prelude::*;

use client_present::{PlanChoice, plan_heading, plan_status};
use client_runtime::re_exports::MasterId;
use client_state::re_exports::{SessionId, TurnId};
use client_state::view::{
    DeviceInfoView, Intent, IntentReply, Mutation, PlanDecision, PlanStanding, PlanView, Q,
    ReadRequest, SessionView,
};
use id_base::PlanId;
use serde_json::json;

use super::history::loaded_view;
use super::{connect, unexpected};
use crate::approval::other_device;
use crate::args::{PlansCommand, PlansShow};
use crate::client::Client;
use crate::config::Settings;
use crate::output;

/// Runs one `plans` command.
///
/// # Errors
///
/// [`ErrorKind::Rejected`] for a plan the session does not have; [`ErrorKind::Conflict`] when
/// the plan cannot be answered now, with the reason; connection and request failures.
pub(crate) async fn run(
    settings: &Settings,
    wanted: Option<&str>,
    command: PlansCommand,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let result = match command {
        PlansCommand::Show(args) => show(&mut client, master, args, json).await,
        PlansCommand::Accept(args) => {
            let at = (Q::new(master, args.session), args.plan);
            answer(&mut client, at, args.start.choice(), &args.note, json).await
        }
        PlansCommand::Reject(args) => {
            let at = (Q::new(master, args.session), args.plan);
            answer(&mut client, at, PlanChoice::Aside, "", json).await
        }
    };
    client.shutdown().await;
    result
}

async fn show(
    client: &mut Client,
    master: MasterId,
    args: PlansShow,
    json: bool,
) -> Result<Exit, Error> {
    let view = loaded_view(client, Q::new(master, args.session)).await?;
    let plan = match args.plan {
        Some(plan) => Some(find(&view, plan)?),
        None => view.current_plan(),
    };
    if json {
        let plan = plan.map(|plan| output::plan(&view, plan));
        output::json_line(&json!({ "plan": plan }))?;
    } else if let Some(plan) = plan {
        let by = plan.decision.map(|made| made.by);
        let own = client.own_device(master);
        let listed = match other_device(by, own, &[]) {
            Some(_) => devices(client, master).await,
            None => Vec::new(),
        };
        let other = other_device(by, own, &listed);
        for line in plan_text(&view, plan, other.as_deref()) {
            output::line(&line)?;
        }
    } else {
        output::note("no plan in this conversation")?;
    }
    Ok(Exit::Success)
}

/// The id first, so it can be copied into an answer, then the plan as it was written.
pub(crate) fn plan_text(view: &SessionView, plan: &PlanView, other: Option<&str>) -> Vec<String> {
    let title = tui_inline::sanitize(&plan.title);
    vec![
        format!("{}  {}", plan.id, plan_status(view, plan, other)),
        format!("{}: {title}", plan_heading(plan.version)),
        String::new(),
        tui_inline::sanitize(&plan.body),
    ]
}

/// The paired devices, for a name; without them the text says "another device".
async fn devices(client: &mut Client, master: MasterId) -> Vec<DeviceInfoView> {
    match client
        .request(Intent::Read(ReadRequest::ListDevices(master)))
        .await
    {
        Ok(IntentReply::Devices(rows)) => rows,
        _ => Vec::new(),
    }
}

fn find(view: &SessionView, plan: PlanId) -> Result<&PlanView, Error> {
    let found = view.plans.get(plan);
    found.ok_or_else(|| cli_err!(Rejected, "the session has no such plan"))
}

/// The last turn the answer is about. An answer sent again with its key must be the same
/// request, so it names the turn that the first one did.
pub(crate) fn answered_leaf(
    view: &SessionView,
    plan: &PlanView,
    choice: PlanChoice,
) -> Option<TurnId> {
    let same = plan.decision.filter(|made| match made.decision {
        PlanDecision::Accepted { .. } => {
            choice != PlanChoice::Aside
                && view.plan_standing(plan.id) != Some(PlanStanding::Proposed)
        }
        PlanDecision::Rejected => choice == PlanChoice::Aside,
    });
    same.map(|made| made.leaf).or(view.active_leaf)
}

async fn answer(
    client: &mut Client,
    (session, plan): (Q<SessionId>, PlanId),
    choice: PlanChoice,
    note: &str,
    json: bool,
) -> Result<Exit, Error> {
    let view = loaded_view(client, session).await?;
    let leaf = answered_leaf(&view, find(&view, plan)?, choice)
        .ok_or_else(|| cli_err!(Rejected, "the session has no messages"))?;
    let respond = Mutation::RespondPlan {
        session,
        plan,
        expected_leaf: leaf,
        answer: choice.answer(note),
    };
    let IntentReply::PlanResponded(responded, replayed) =
        client.request(Intent::Mutate(respond)).await?
    else {
        return Err(unexpected());
    };
    if json {
        output::json_line(&json!({
            "plan": responded.plan.to_string(),
            "decision": output::plan_decision(responded.decision),
            "replayed": output::replayed(replayed),
        }))?;
    } else {
        output::line(client_present::plan_decided(responded.decision))?;
    }
    Ok(Exit::Success)
}
