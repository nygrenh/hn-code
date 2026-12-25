//! Action targets qualified by their owning master.
use crate::prelude::*;

use id_base::{
    ApprovalId, DeviceId, InviteId, ItemId, MasterId, PlanId, ProfileId, ProjectId, SessionId,
    SummaryChoiceId,
};

use crate::view::{Mutation, StopRequest};

/// The entity or collection an action changes.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Target {
    /// A session.
    Session(Q<SessionId>),
    /// An existing queue item.
    Queue(Q<ItemId>),
    /// An approval.
    Approval(Q<ApprovalId>),
    /// A plan.
    Plan(Q<PlanId>),
    /// A question which model writes a summary.
    SummaryChoice(Q<SummaryChoiceId>),
    /// An existing model profile.
    Profile(Q<ProfileId>),
    /// A project or its session collection.
    Project(Q<ProjectId>),
    /// A paired device.
    Device(Q<DeviceId>),
    /// An existing invite.
    Invite(Q<InviteId>),
    /// The master's project collection.
    Projects(MasterId),
    /// The master's profile collection.
    Profiles(MasterId),
    /// The master's invite collection.
    Invites(MasterId),
}

impl Target {
    /// The target a mutation changes.
    pub fn of(mutation: &Mutation) -> Self {
        match mutation {
            Mutation::RegisterProject { master, .. } => Self::Projects(*master),
            Mutation::AddProfile { master, .. } => Self::Profiles(*master),
            Mutation::CreateInvite { master, .. } => Self::Invites(*master),
            Mutation::UpdateProject { project, .. }
            | Mutation::ArchiveProject { project }
            | Mutation::UnarchiveProject { project, .. }
            | Mutation::CreateSession { project, .. } => Self::Project(*project),
            Mutation::UpdateProfile {
                master, profile, ..
            }
            | Mutation::SetProfileSecret {
                master, profile, ..
            } => Self::Profile(Q::new(*master, *profile)),
            Mutation::RenameDevice { master, device, .. }
            | Mutation::RevokeDevice { master, device } => Self::Device(Q::new(*master, *device)),
            Mutation::RevokeInvite { master, invite } => Self::Invite(Q::new(*master, *invite)),
            Mutation::MoveQueueItem { session, item, .. }
            | Mutation::ReplaceQueueItem { session, item, .. }
            | Mutation::SetQueueItemOptions { session, item, .. }
            | Mutation::CancelQueueItem { session, item, .. }
            | Mutation::Retry { session, item, .. }
            | Mutation::Stop {
                session,
                request: StopRequest::Item(item),
            } => Self::Queue(Q::new(session.master(), *item)),
            Mutation::RespondApproval {
                session, approval, ..
            } => Self::Approval(Q::new(session.master(), *approval)),
            Mutation::RespondPlan { session, plan, .. } => {
                Self::Plan(Q::new(session.master(), *plan))
            }
            Mutation::RespondSummaryChoice {
                session, choice, ..
            } => Self::SummaryChoice(Q::new(session.master(), *choice)),
            Mutation::RenameSession { session, .. }
            | Mutation::ArchiveSession { session }
            | Mutation::UnarchiveSession { session }
            | Mutation::DeleteSession { session }
            | Mutation::SendTurn { session, .. }
            | Mutation::Regenerate { session, .. }
            | Mutation::EditAndResend { session, .. }
            | Mutation::SetActiveBranch { session, .. }
            | Mutation::Summarise { session, .. }
            | Mutation::SelectContextRoot { session, .. }
            | Mutation::SetPolicy { session, .. }
            | Mutation::GenerateTitle { session }
            | Mutation::Stop {
                session,
                request: StopRequest::RunningTurn | StopRequest::Everything,
            }
            | Mutation::Execute { session, .. } => Self::Session(*session),
        }
    }
}
