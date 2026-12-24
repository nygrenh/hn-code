//! Holds the plan a script proposed until the script succeeded.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::{Mutex, PoisonError};

use agent::ScriptProposals;
use session::{MAX_PLAN_BYTES, MAX_PLAN_TITLE_BYTES, PlanDraft};

/// The one plan of a running script.
#[derive(Default)]
pub(super) struct StagedPlan(Mutex<Option<PlanDraft>>);

impl StagedPlan {
    pub(super) fn into_draft(self) -> Option<PlanDraft> {
        self.0.into_inner().unwrap_or_else(PoisonError::into_inner)
    }
}

impl ScriptProposals for StagedPlan {
    fn max_plan_bytes(&self) -> usize {
        MAX_PLAN_BYTES
    }

    fn propose(&self, title: &str, plan: &str) -> Result<(), agent::Error> {
        let mut staged = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if staged.is_some() {
            return Err(refused(
                "this script already proposed a plan; propose one complete plan per script",
            ));
        }
        check("title", title, MAX_PLAN_TITLE_BYTES)?;
        check("plan", plan, MAX_PLAN_BYTES)?;
        let draft = PlanDraft::new(title, plan).map_err(|error| refused(error.message()))?;
        *staged = Some(draft);
        Ok(())
    }
}

/// Says what is wrong with a text in words the model can act on.
fn check(name: &str, text: &str, limit: usize) -> Result<(), agent::Error> {
    if text.trim().is_empty() {
        return Err(refused(format!("the {name} is empty")));
    }
    if text.len() > limit {
        let bytes = text.len();
        return Err(refused(format!(
            "the {name} is {bytes} bytes and the limit is {limit}; shorten it"
        )));
    }
    Ok(())
}

fn refused(message: impl Into<String>) -> agent::Error {
    agent::Error::new(agent::ErrorKind::InvalidRequest, message)
}
