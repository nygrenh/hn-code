//! Session kinds.
use crate::prelude::*;

use event_records::{self as records, BoundedText, BoundedVec, BranchCause};
use id_base::{ApprovalId, ItemId, MasterId, ProfileId, ProjectId, RuleId, TurnId};
use work_queue::{ApprovalTimeout, Mode, Title};

use crate::{
    AllowRule,
    convert::{mode_from_record, mode_to_record, record_error},
    event::empty_ext,
};

/// The genesis event binding the session to its master and project.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionCreated {
    /// The owning master.
    pub master_id: MasterId,
    /// The project.
    pub project_id: ProjectId,
    /// The initial mode.
    pub mode: Mode,
    /// The initial default profile.
    pub default_profile_id: Option<ProfileId>,
}

impl TryFrom<records::SessionCreated> for SessionCreated {
    type Error = Error;

    fn try_from(body: records::SessionCreated) -> Result<Self, Error> {
        Ok(Self {
            master_id: body.master_id,
            project_id: body.project_id,
            mode: mode_from_record(body.mode)?,
            default_profile_id: body.default_profile_id,
        })
    }
}

impl TryFrom<SessionCreated> for records::SessionCreated {
    type Error = Error;

    fn try_from(event: SessionCreated) -> Result<Self, Error> {
        Ok(Self {
            master_id: event.master_id,
            project_id: event.project_id,
            mode: mode_to_record(event.mode),
            default_profile_id: event.default_profile_id,
            ext: empty_ext(),
        })
    }
}

/// Who set a title.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TitleSource {
    /// Generated.
    Auto,
    /// A device's rename.
    User,
}

/// The session title changed.
#[derive(Clone, Eq, PartialEq)]
pub struct TitleSet {
    /// The new title.
    pub title: Title,
    /// Who set it.
    pub source: TitleSource,
    /// The control or background item behind it.
    pub item_id: Option<ItemId>,
}

debug_fields!(TitleSet: source, item_id);

impl TryFrom<records::TitleSet> for TitleSet {
    type Error = Error;

    fn try_from(body: records::TitleSet) -> Result<Self, Error> {
        let source = match body.source {
            records::TitleSource::Auto => TitleSource::Auto,
            records::TitleSource::User => TitleSource::User,
            records::TitleSource::Unknown(_) => {
                return Err(session_err!(
                    InvalidEvent { field: "source" },
                    "unknown title source"
                ));
            }
        };
        let title = Title::new(body.title.into_string()).map_err(|source| {
            session_err!(InvalidEvent { field: "title" }, "invalid title", source)
        })?;
        Ok(Self {
            title,
            source,
            item_id: body.item_id,
        })
    }
}

impl TryFrom<TitleSet> for records::TitleSet {
    type Error = Error;

    fn try_from(event: TitleSet) -> Result<Self, Error> {
        Ok(Self {
            title: BoundedText::new(event.title.as_str()).map_err(record_error)?,
            source: match event.source {
                TitleSource::Auto => records::TitleSource::Auto,
                TitleSource::User => records::TitleSource::User,
            },
            item_id: event.item_id,
            ext: empty_ext(),
        })
    }
}

/// The resulting session policy, not a delta.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PolicySet {
    /// The `set_policy` item.
    pub item_id: Option<ItemId>,
    /// The resulting mode.
    pub mode: Mode,
    /// The resulting default profile.
    pub default_profile_id: Option<ProfileId>,
    /// The resulting approval timeout.
    pub approval_timeout: Option<ApprovalTimeout>,
    /// Rules added, with ids minted when the policy was applied.
    pub rules_added: Vec<AllowRule>,
    /// Rules removed.
    pub rules_removed: Vec<RuleId>,
}

impl TryFrom<records::PolicySet> for PolicySet {
    type Error = Error;

    fn try_from(body: records::PolicySet) -> Result<Self, Error> {
        let approval_timeout = body
            .approval_timeout_ms
            .map(ApprovalTimeout::from_millis)
            .transpose()
            .map_err(|source| {
                session_err!(
                    InvalidEvent {
                        field: "approval_timeout_ms"
                    },
                    "approval timeout out of range",
                    source
                )
            })?;
        Ok(Self {
            item_id: body.item_id,
            mode: mode_from_record(body.mode)?,
            default_profile_id: body.default_profile_id,
            approval_timeout,
            rules_added: body
                .rules_added
                .into_vec()
                .into_iter()
                .map(AllowRule::try_from)
                .collect::<Result<_, _>>()?,
            rules_removed: body.rules_removed.into_vec(),
        })
    }
}

impl TryFrom<PolicySet> for records::PolicySet {
    type Error = Error;

    fn try_from(event: PolicySet) -> Result<Self, Error> {
        let rules_added = event
            .rules_added
            .into_iter()
            .map(records::AllowRule::try_from)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            item_id: event.item_id,
            mode: mode_to_record(event.mode),
            default_profile_id: event.default_profile_id,
            approval_timeout_ms: event.approval_timeout.map(ApprovalTimeout::as_millis),
            rules_added: BoundedVec::new(rules_added).map_err(record_error)?,
            rules_removed: BoundedVec::new(event.rules_removed).map_err(record_error)?,
            ext: empty_ext(),
        })
    }
}

/// An allow-rule remembered from an approval.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AllowRuleAdded {
    /// The rule, with its minted id.
    pub rule: AllowRule,
    /// The approval that remembered it.
    pub approval_id: Option<ApprovalId>,
}

impl TryFrom<records::AllowRuleAdded> for AllowRuleAdded {
    type Error = Error;

    fn try_from(body: records::AllowRuleAdded) -> Result<Self, Error> {
        Ok(Self {
            rule: body.rule.try_into()?,
            approval_id: body.approval_id,
        })
    }
}

impl TryFrom<AllowRuleAdded> for records::AllowRuleAdded {
    type Error = Error;

    fn try_from(event: AllowRuleAdded) -> Result<Self, Error> {
        Ok(Self {
            rule: event.rule.try_into()?,
            approval_id: event.approval_id,
            ext: empty_ext(),
        })
    }
}

mirror_event!(
    /// The shared active branch leaf changed.
    ActiveBranchSet {
        /// The new leaf.
        leaf_turn_id: TurnId,
        /// The `set_active_branch` item.
        item_id: Option<ItemId>,
        /// Why it changed.
        cause: BranchCause,
    }
);

debug_fields!(ActiveBranchSet: leaf_turn_id, item_id, cause);
