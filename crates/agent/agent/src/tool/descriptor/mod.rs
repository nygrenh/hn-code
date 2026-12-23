use crate::prelude::*;

use std::{fmt, time::Duration};

const MAX_DESCRIPTION_BYTES: usize = 4 * 1024;
const MAX_INPUT_SCHEMA_BYTES: usize = 64 * 1024;

/// What a tool can do to the world. Mode policy decides per effect.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Effect {
    /// Reads the workspace.
    ReadWorkspace,
    /// Changes the workspace.
    WriteWorkspace,
    /// Runs a process.
    RunProcess,
    /// Reaches the network.
    Network,
    /// Anything else outside hn-code's control; the default for MCP tools.
    External,
    /// Delegates governance of script children to the engine.
    Delegates,
}

impl Effect {
    /// Every effect, in bit order.
    pub const ALL: [Self; 6] = [
        Self::ReadWorkspace,
        Self::WriteWorkspace,
        Self::RunProcess,
        Self::Network,
        Self::External,
        Self::Delegates,
    ];

    const fn bit(self) -> u32 {
        match self {
            Self::ReadWorkspace => 1 << 0,
            Self::WriteWorkspace => 1 << 1,
            Self::RunProcess => 1 << 2,
            Self::Network => 1 << 3,
            Self::External => 1 << 4,
            Self::Delegates => 1 << 5,
        }
    }
}

/// A set of [`Effect`]s.
#[derive(Clone, Copy, Default, Eq, Hash, PartialEq)]
pub struct EffectSet(u32);

impl EffectSet {
    /// The empty set.
    pub const EMPTY: Self = Self(0);

    /// Returns the set with `effect` added.
    #[must_use]
    pub const fn with(self, effect: Effect) -> Self {
        Self(self.0 | effect.bit())
    }

    /// Returns whether `effect` is in the set.
    pub const fn contains(self, effect: Effect) -> bool {
        self.0 & effect.bit() != 0
    }

    /// Returns the effects in the set, in bit order.
    pub fn iter(self) -> impl Iterator<Item = Effect> {
        EffectSetIter { set: self, next: 0 }
    }

    /// Returns the bits, as stored in `ToolCallRequested.effects`.
    pub const fn bits(self) -> u32 {
        self.0
    }
}

impl From<Effect> for EffectSet {
    fn from(effect: Effect) -> Self {
        Self::EMPTY.with(effect)
    }
}

impl FromIterator<Effect> for EffectSet {
    fn from_iter<I: IntoIterator<Item = Effect>>(effects: I) -> Self {
        effects.into_iter().fold(Self::EMPTY, Self::with)
    }
}

impl IntoIterator for EffectSet {
    type Item = Effect;
    type IntoIter = EffectSetIter;

    fn into_iter(self) -> Self::IntoIter {
        EffectSetIter { set: self, next: 0 }
    }
}

/// The effects in an [`EffectSet`], in bit order.
#[derive(Clone, Debug)]
pub struct EffectSetIter {
    set: EffectSet,
    next: usize,
}

impl Iterator for EffectSetIter {
    type Item = Effect;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(effect) = Effect::ALL.get(self.next).copied() {
            self.next += 1;
            if self.set.contains(effect) {
                return Some(effect);
            }
        }
        None
    }
}

impl fmt::Debug for EffectSet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_set().entries(self.iter()).finish()
    }
}

/// The shape of a tool's output.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OutputKind {
    /// Text returned once.
    Text,
    /// Process output, streamed through [`ToolContext::progress`].
    Process,
    /// A diff of the workspace.
    Diff,
}

/// A tool's execution deadlines.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ToolDeadlines {
    default_deadline: Duration,
    max_deadline: Duration,
}

impl ToolDeadlines {
    /// The deadlines of a delegated tool: unbounded here, bounded by the turn budget.
    pub const TURN_BUDGET: Self = Self {
        default_deadline: Duration::MAX,
        max_deadline: Duration::MAX,
    };

    /// Validates the deadlines.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `default_deadline` is zero or
    /// above `max_deadline`. The global `tool_deadline_max` is the engine's to
    /// apply. No side effects.
    pub fn try_new(default_deadline: Duration, max_deadline: Duration) -> Result<Self, Error> {
        if default_deadline.is_zero() || default_deadline > max_deadline {
            return Err(agent_err!(InvalidRequest, "tool deadlines are invalid"));
        }
        Ok(Self {
            default_deadline,
            max_deadline,
        })
    }

    /// Returns the deadline when a call does not ask for one.
    pub const fn default_deadline(self) -> Duration {
        self.default_deadline
    }

    /// Returns the longest deadline a call may ask for.
    pub const fn max_deadline(self) -> Duration {
        self.max_deadline
    }
}

/// The name of the single delegated tool; never a native tool name.
pub const RUN_SCRIPT_NAME: &str = "run_script";

/// Which entry point runs a tool, and so which deadline model applies.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ToolClass {
    /// An ordinary [`crate::Tool`] with concrete deadlines.
    Native,
    /// A [`crate::DelegatedTool`] bounded by the turn budget only.
    Delegated,
}

/// What a tool is and what it may do.
#[derive(Clone, Eq, PartialEq)]
pub struct ToolDescriptor {
    class: ToolClass,
    signature: Option<ToolSignature>,
    name: ToolName,
    description: String,
    input_schema: String,
    effects: EffectSet,
    deadlines: ToolDeadlines,
    output: OutputKind,
}

impl ToolDescriptor {
    /// Validates a descriptor. `input_schema` is opaque JSON Schema text.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `description` or
    /// `input_schema` is empty or too large, or effects/deadlines are not native. Schema syntax is checked by the
    /// adapter that sends it. No side effects.
    pub fn try_new(
        name: ToolName,
        description: impl Into<String>,
        input_schema: impl Into<String>,
        effects: EffectSet,
        deadlines: ToolDeadlines,
        output: OutputKind,
    ) -> Result<Self, Error> {
        if effects == EffectSet::EMPTY
            || effects.contains(Effect::Delegates)
            || deadlines == ToolDeadlines::TURN_BUDGET
        {
            return Err(agent_err!(
                InvalidRequest,
                "native tool effects or deadlines are invalid"
            ));
        }
        Self::new_descriptor(
            ToolClass::Native,
            name,
            description.into(),
            input_schema.into(),
            effects,
            deadlines,
            output,
        )
    }

    fn new_descriptor(
        class: ToolClass,
        name: ToolName,
        description: String,
        input_schema: String,
        effects: EffectSet,
        deadlines: ToolDeadlines,
        output: OutputKind,
    ) -> Result<Self, Error> {
        if description.is_empty() || description.len() > MAX_DESCRIPTION_BYTES {
            return Err(agent_err!(InvalidRequest, "tool description is invalid"));
        }
        if input_schema.is_empty() || input_schema.len() > MAX_INPUT_SCHEMA_BYTES {
            return Err(agent_err!(InvalidRequest, "tool input schema is invalid"));
        }
        Ok(Self {
            class,
            signature: None,
            name,
            description,
            input_schema,
            effects,
            deadlines,
            output,
        })
    }

    /// Validates the descriptor of the delegated tool.
    ///
    /// It has the sole [`Effect::Delegates`] effect and [`ToolDeadlines::TURN_BUDGET`] as its
    /// deadlines: only the turn budget bounds it.
    ///
    /// # Errors
    ///
    /// As [`Self::try_new`], plus [`ErrorKind::InvalidRequest`] when `name` is
    /// not [`RUN_SCRIPT_NAME`]. No side effects.
    pub fn try_new_delegated(
        name: ToolName,
        description: impl Into<String>,
        input_schema: impl Into<String>,
    ) -> Result<Self, Error> {
        if name.as_str() != RUN_SCRIPT_NAME {
            return Err(agent_err!(InvalidRequest, "delegated tool name is invalid"));
        }
        Self::new_descriptor(
            ToolClass::Delegated,
            name,
            description.into(),
            input_schema.into(),
            Effect::Delegates.into(),
            ToolDeadlines::TURN_BUDGET,
            OutputKind::Text,
        )
    }

    /// Declares typed input and result shapes for scripts.
    #[must_use]
    pub fn with_signature(mut self, signature: ToolSignature) -> Self {
        self.signature = Some(signature);
        self
    }

    /// Returns which entry point runs the tool.
    pub const fn class(&self) -> ToolClass {
        self.class
    }

    /// Returns the typed declarations for scripts, if declared.
    pub const fn signature(&self) -> Option<&ToolSignature> {
        self.signature.as_ref()
    }

    /// Returns the tool's name.
    pub const fn name(&self) -> &ToolName {
        &self.name
    }

    /// Returns the description shown to the model.
    pub fn description(&self) -> &str {
        &self.description
    }

    /// Returns the JSON Schema text of the arguments.
    pub fn input_schema(&self) -> &str {
        &self.input_schema
    }

    /// Returns the tool's effects.
    pub const fn effects(&self) -> EffectSet {
        self.effects
    }

    /// Returns the tool's deadlines.
    pub const fn deadlines(&self) -> ToolDeadlines {
        self.deadlines
    }

    /// Returns the shape of the tool's output.
    pub const fn output(&self) -> OutputKind {
        self.output
    }
}

impl fmt::Debug for ToolDescriptor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ToolDescriptor")
            .field("name", &self.name)
            .field("effects", &self.effects)
            .field("deadlines", &self.deadlines)
            .field("output", &self.output)
            .field("class", &self.class)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effect_set_into_iter_matches_iter() {
        let effects = EffectSet::from_iter([Effect::ReadWorkspace, Effect::Network]);
        assert_eq!(
            effects.into_iter().collect::<Vec<_>>(),
            [Effect::ReadWorkspace, Effect::Network,]
        );
    }
}
