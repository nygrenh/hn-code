//! What a master offers the composer: modes and model profiles, as it reported them.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::fmt;

use client_state::re_exports::ProfileId;
use client_state::view::{Mode, ModelServerView, ProfileView, ProviderKind, TurnOverrides};

/// One master's modes and profiles; empty until it answered.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Offers {
    /// Modes from `GetMasterInfo`.
    pub(crate) modes: Vec<Mode>,
    /// Profiles from `ListProfiles`.
    pub(crate) profiles: Vec<ProfileView>,
    /// The model servers of the profiles.
    pub(crate) servers: Vec<ModelServerView>,
    /// Provider kinds as `(kind, label)`, from `GetMasterInfo`.
    pub(crate) provider_kinds: Vec<(ProviderKind, String)>,
}

/// A mode picker entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ModeChoice {
    /// The session's mode, while it is unknown.
    Default,
    /// An override.
    Mode(Mode),
}

impl fmt::Display for ModeChoice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Default => formatter.write_str("session mode"),
            Self::Mode(mode) => formatter.write_str(&crate::labels::mode_name(*mode)),
        }
    }
}

impl ModeChoice {
    /// The mode override this entry stands for.
    pub(crate) const fn mode(self) -> Option<Mode> {
        match self {
            Self::Default => None,
            Self::Mode(mode) => Some(mode),
        }
    }
}

/// A model picker entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ProfileChoice {
    /// The session's default profile.
    Default,
    /// An override, with its label.
    Profile(ProfileId, String),
}

impl fmt::Display for ProfileChoice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Default => formatter.write_str("session model"),
            Self::Profile(_, label) => formatter.write_str(label),
        }
    }
}

impl ProfileChoice {
    /// The profile override this entry stands for.
    pub(crate) const fn profile(&self) -> Option<ProfileId> {
        match self {
            Self::Default => None,
            Self::Profile(id, _) => Some(*id),
        }
    }
}

fn profile_label(profile: &ProfileView) -> String {
    if profile.model.is_empty() || profile.model == profile.name {
        profile.name.clone()
    } else {
        format!("{} ({})", profile.name, profile.model)
    }
}

impl Offers {
    /// Mode entries: the master's modes, led by a session entry only while the
    /// session's own mode is unknown; empty until the master reported them.
    pub(crate) fn mode_choices(&self, session: Option<Mode>) -> Vec<ModeChoice> {
        if self.modes.is_empty() {
            return Vec::new();
        }
        let own = session.is_none().then_some(ModeChoice::Default);
        own.into_iter()
            .chain(self.modes.iter().copied().map(ModeChoice::Mode))
            .collect()
    }

    /// Model entries: the session default, then the master's profiles; empty
    /// until the master listed them.
    pub(crate) fn profile_choices(&self) -> Vec<ProfileChoice> {
        if self.profiles.is_empty() {
            return Vec::new();
        }
        std::iter::once(ProfileChoice::Default)
            .chain(
                self.profiles
                    .iter()
                    .map(|p| ProfileChoice::Profile(*p.id.id(), profile_label(p))),
            )
            .collect()
    }

    /// The mode entry `overrides` selects.
    pub(crate) fn mode_selected(overrides: TurnOverrides, session: Option<Mode>) -> ModeChoice {
        overrides
            .mode
            .or(session)
            .map_or(ModeChoice::Default, ModeChoice::Mode)
    }

    /// The model entry `overrides` selects; an unlisted profile shows its id.
    pub(crate) fn profile_selected(&self, overrides: TurnOverrides) -> ProfileChoice {
        let Some(id) = overrides.profile else {
            return ProfileChoice::Default;
        };
        let label = self
            .profiles
            .iter()
            .find(|p| *p.id.id() == id)
            .map_or_else(|| id.to_string(), profile_label);
        ProfileChoice::Profile(id, label)
    }
}
