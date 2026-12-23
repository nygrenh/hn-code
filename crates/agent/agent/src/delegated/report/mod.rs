//! Adapter-observed delivery and unused-intent counts.
use crate::prelude::*;

/// The script adapter's evidence about results it delivered and intents it discarded.
/// The engine combines this with the durable child fold.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ScriptReport {
    undelivered: u32,
    unconsumed_reads: u32,
    unreleased_effects: u32,
    unreleased_first_names: Vec<String>,
}

impl ScriptReport {
    /// Constructs bounded report metadata.
    /// # Errors
    /// Invalid names, more than four preview names, or more names than discarded effects.
    /// # Panics
    /// Never.
    pub fn try_new(
        undelivered: u32,
        unconsumed_reads: u32,
        unreleased_effects: u32,
        unreleased_first_names: Vec<String>,
    ) -> Result<Self, Error> {
        if unreleased_first_names.len() > 4
            || unreleased_first_names.len() as u32 > unreleased_effects
            || unreleased_first_names.iter().any(|name| {
                name.is_empty() || name.len() > 64 || name.chars().any(char::is_control)
            })
        {
            return Err(agent_err!(InvalidResponse, "script report is invalid"));
        }
        Ok(Self {
            undelivered,
            unconsumed_reads,
            unreleased_effects,
            unreleased_first_names,
        })
    }

    /// Completed children whose results were not delivered to the helper.
    pub const fn undelivered(&self) -> u32 {
        self.undelivered
    }
    /// Reads left unconsumed by the script.
    pub const fn unconsumed_reads(&self) -> u32 {
        self.unconsumed_reads
    }
    /// Deferred effects whose admission never happened.
    pub const fn unreleased_effects(&self) -> u32 {
        self.unreleased_effects
    }
    /// A bounded preview of deferred effect names.
    pub fn unreleased_first_names(&self) -> &[String] {
        &self.unreleased_first_names
    }
}
