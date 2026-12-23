//! The initial policy a saved default produces for a new session.
use crate::prelude::*;

use catalog::{Permission, SessionDefaults};
use work_queue::{
    AllowMatcher, AllowRuleSpec, AllowRuleTool, Effect, PolicyRuleChange, ProfileChoice, SetPolicy,
    TimeoutChoice,
};

/// Allow-rules for the permissions the defaults grant, or `None` when all of them ask.
/// The master writes them into the session's genesis commit.
pub(crate) fn policy(defaults: &SessionDefaults) -> Result<Option<SetPolicy>, Error> {
    let tool = AllowRuleTool::new("*")
        .map_err(|source| master_runtime_err!(Internal, "invalid wildcard tool", source))?;
    let rules: Vec<PolicyRuleChange> = [
        (defaults.edit, Effect::WriteWorkspace),
        (defaults.run_commands, Effect::RunProcess),
    ]
    .into_iter()
    .filter(|(permission, _)| *permission == Permission::Allow)
    .map(|(_, effect)| {
        PolicyRuleChange::Add(AllowRuleSpec {
            tool: tool.clone(),
            effect,
            matcher: AllowMatcher::Any,
            environment: None,
        })
    })
    .collect();
    if rules.is_empty() {
        return Ok(None);
    }
    SetPolicy::new(None, ProfileChoice::Keep, TimeoutChoice::Keep, rules)
        .map(Some)
        .map_err(|source| master_runtime_err!(Internal, "invalid default policy", source))
}
