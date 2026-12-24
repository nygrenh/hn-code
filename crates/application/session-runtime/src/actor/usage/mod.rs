//! What the context usage of the session is measured on.
use crate::prelude::*;

use crate::context_usage::{TargetModel, UsageTarget};

use super::SessionActor;

impl SessionActor {
    /// Asks for a new value when a subscriber waits for one.
    pub(super) fn measure_usage(&mut self) -> Result<(), Error> {
        let target = self.usage_target()?;
        self.usage.request(target)
    }

    /// The active branch, with the running turn's model or else the session's profile.
    pub(super) fn usage_target(&self) -> Result<UsageTarget, Error> {
        let head = self
            .session
            .head()
            .ok_or_else(|| session_runtime_err!(Internal, "an open session has a head"))?;
        let state = self.session.state();
        let running = state.running().and(self.turn.as_ref());
        Ok(UsageTarget {
            head_seq: head.seq(),
            leaf: state.tree().active_leaf(),
            model: match running {
                Some(child) => TargetModel::Running(child.model.clone()),
                None => TargetModel::Profile(state.policy().default_profile()),
            },
        })
    }
}
