//! Terminal rendering of shared follow-up actions.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashMap;

use client_present::{Case, NextStep, Wording, profile_name};
use client_state::re_exports::ProfileId;

pub(crate) fn wording_lines(
    wording: Wording,
    profiles: &HashMap<ProfileId, String>,
) -> impl Iterator<Item = String> {
    let headline = wording.headline(Case::Lower);
    let summary = match wording.detail {
        Some(detail) => format!("{headline}: {detail}"),
        None => headline,
    };
    let next = wording.next.map(|next| next_step_text(next, profiles));
    std::iter::once(summary).chain(next)
}

fn next_step_text(next: NextStep, profiles: &HashMap<ProfileId, String>) -> String {
    match next {
        NextStep::ReplaceKey { profile } => {
            let name = profile.and_then(|id| profiles.get(&id));
            match name {
                Some(name) => {
                    let name = profile_name(name);
                    format!(
                        "replace the API key with `hn-code profiles update \"{name}\" --set-key`"
                    )
                }
                None => String::from(
                    "replace the API key with `hn-code profiles update <profile> --set-key`",
                ),
            }
        }
        NextStep::Reconnect { .. } => String::from("reconnect to the master"),
        NextStep::Retry => String::from("try again"),
        NextStep::UpdateApp => String::from("update hn-code"),
        NextStep::UpdateMaster => String::from("update hn-code on the master's computer"),
        NextStep::RestartMaster { .. } => String::from("restart the master"),
        NextStep::ChooseModel => String::from("pick another model with `/model NAME`"),
        NextStep::ChooseProfile => String::from("choose a profile with `/model NAME`"),
        NextStep::ReviewProfile => String::from("review the profile's settings"),
        NextStep::NewSession => String::from("start a new session"),
        NextStep::Refresh => String::from("check the current state before trying again"),
        NextStep::Pair => String::from("pair this device with the master"),
        NextStep::ReviewBilling => String::from("review the provider account's billing settings"),
        NextStep::ReviewWorkspace => String::from("check the workspace for changes"),
    }
}
