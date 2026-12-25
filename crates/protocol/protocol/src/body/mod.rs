//! Typed bodies by kind: [`ClientBody`] (C→S) and [`ServerBody`] (S→C).
//!
//! Bodies serialize as the inner DTO (the kind is in the header), and decode
//! with [`ClientBody::deserialize_kind`] / [`ServerBody::deserialize_kind`],
//! which a codec calls with its own deserializer.
use crate::prelude::*;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::bootstrap::{Hello, Reject, Welcome};
use crate::kind::Direction;
use crate::msg::{
    approval::*, blob::*, catalog::*, choice::*, connection::*, delta::*, environment::*, error::*,
    models::*, pairing::*, plan::*, profile::*, push::*, queue::*, scratch::*, script::*,
    subscribe::*, usage::*, work::*,
};

/// A DTO that is the body of exactly one kind.
pub trait WireBody: Validate + Serialize + for<'de> Deserialize<'de> {
    /// The kind this DTO is the body of.
    const KIND: Kind;
}

wire_body! {
    Hello => HELLO,
    Welcome => WELCOME,
    Reject => REJECT,
}

/// Declares a body enum with one variant per DTO, named after the DTO.
macro_rules! body_enum {
    ($(#[$meta:meta])* $name:ident, $direction:ident { $($ty:ident),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Eq, PartialEq)]
        pub enum $name {
            $(
                #[doc = concat!("`", stringify!($ty), "`.")]
                $ty($ty),
            )+
        }

        impl $name {
            /// The direction of these bodies.
            pub const DIRECTION: Direction = Direction::$direction;

            /// The kind of this body.
            pub const fn kind(&self) -> Kind {
                match self {
                    $(Self::$ty(_) => <$ty as WireBody>::KIND,)+
                }
            }

            /// Decodes the body of `kind`; `Ok(None)` if `kind` has no body in
            /// this direction. Nothing is consumed in that case.
            ///
            /// # Errors
            ///
            /// Returns the deserializer's error for a malformed body.
            pub fn deserialize_kind<'de, D>(kind: Kind, deserializer: D) -> Result<Option<Self>, D::Error>
            where
                D: Deserializer<'de>,
            {
                $(
                    if kind == <$ty as WireBody>::KIND {
                        return <$ty as Deserialize>::deserialize(deserializer)
                            .map(|body| Some(Self::$ty(body)));
                    }
                )+
                Ok(None)
            }
        }

        impl Validate for $name {
            fn validate(&self) -> Result<(), Error> {
                match self {
                    $(Self::$ty(body) => body.validate(),)+
                }
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                match self {
                    $(Self::$ty(body) => body.serialize(serializer),)+
                }
            }
        }

        $(impl From<$ty> for $name {
            fn from(body: $ty) -> Self {
                Self::$ty(body)
            }
        })+
    };
}

body_enum!(
    /// Every client-to-master body.
    ClientBody,
    ClientToServer {
        Hello,
        Ping,
        Goodbye,
        CancelRequest,
        GetMasterInfo,
        Pair,
        CreateInvite,
        ListInvites,
        RevokeInvite,
        ListDevices,
        RenameDevice,
        RevokeDevice,
        ListProjects,
        RegisterProject,
        UpdateProject,
        ArchiveProject,
        CreateSession,
        RenameSession,
        ArchiveSession,
        UnarchiveSession,
        DeleteSession,
        ListSessions,
        SearchSessions,
        GetSession,
        ReopenSession,
        GetSessionPolicy,
        UnarchiveProject,
        GetSessionDefaults,
        SetSessionDefaults,
        GetProjectEnvironment,
        ConfigureEnvironment,
        InspectEnvironment,
        CaptureEnvironment,
        CancelEnvironmentCapture,
        ActivateEnvironment,
        ClearEnvironment,
        ListProfiles,
        AddProfile,
        UpdateProfile,
        SetProfileSecret,
        RemoveProfile,
        ListModels,
        ListLocalModels,
        ProbeLocalModels,
        SetModelServer,
        EnqueueTurn,
        EnqueueRegenerate,
        EnqueueEditAndResend,
        EnqueueRetry,
        EnqueueSetActiveBranch,
        EnqueueSetPolicy,
        EnqueueExecute,
        EnqueueGenerateTitle,
        EnqueueSummarise,
        EnqueueSelectContextRoot,
        MoveQueueItem,
        ReplaceQueueItem,
        SetQueueItemOptions,
        CancelQueueItem,
        Stop,
        ListQueue,
        GetWorkItem,
        RespondApproval,
        ListApprovals,
        ReadToolArgs,
        ReadChildren,
        ReadScripts,
        ReadOpenScript,
        RespondPlan,
        RespondSummaryChoice,
        ReadSummaryChoice,
        SubscribeSessionList,
        SubscribeSession,
        SubscribeQueue,
        SubscribeAttention,
        Unsubscribe,
        ReadBlob,
        PutBlobBegin,
        PutBlobChunk,
        PutBlobFinish,
        PutBlobAbort,
        ListScratch,
        ReadScratch,
    }
);

body_enum!(
    /// Every master-to-client body.
    ServerBody,
    ServerToClient {
        Welcome,
        Reject,
        Pong,
        Goodbye,
        MasterInfo,
        WireError,
        Paired,
        InviteCreated,
        InviteList,
        InviteRevoked,
        DeviceList,
        DeviceUpdated,
        ProjectList,
        ProjectUpdated,
        SessionUpdated,
        SessionDeleted,
        SessionPage,
        SessionDetail,
        SessionPolicyInfo,
        SessionDefaultsInfo,
        ProjectEnvironmentInfo,
        EnvironmentSource,
        ProfileList,
        ProfileUpdated,
        ProfileRemoved,
        ModelPage,
        LocalModels,
        ProbedLocalModels,
        ModelServerInfo,
        Enqueued,
        QueueItemEdited,
        StopAccepted,
        QueuePage,
        WorkItemDetail,
        ApprovalResponded,
        ApprovalList,
        ToolArgs,
        ChildrenPage,
        ScriptsPage,
        OpenScriptPage,
        PlanResponded,
        SummaryChoiceResponded,
        SummaryChoiceInfo,
        Subscribed,
        Unsubscribed,
        SessionEvents,
        Live,
        SessionListSnapshotPage,
        SessionListChanges,
        QueueSnapshotPage,
        QueueChanges,
        AttentionSnapshotPage,
        AttentionChanges,
        SessionStatusPush,
        ContextUsagePush,
        SubscriptionReset,
        SubscriptionEnded,
        BlockSnapshot,
        BlockDelta,
        ToolArgsDelta,
        ToolOutputDelta,
        TurnProgress,
        DeltaGap,
        SummaryProgress,
        BlobChunk,
        PutBlobReady,
        PutBlobAck,
        BlobStored,
        PutBlobAborted,
        ScratchPage,
        ScratchChunk,
    }
);

/// A body of either direction.
#[derive(Debug, Eq, PartialEq)]
pub enum Body {
    /// Client to master.
    Client(ClientBody),
    /// Master to client.
    Server(ServerBody),
}

impl Body {
    /// The kind of this body.
    pub const fn kind(&self) -> Kind {
        match self {
            Self::Client(body) => body.kind(),
            Self::Server(body) => body.kind(),
        }
    }

    /// The direction of this body.
    pub const fn direction(&self) -> Direction {
        match self {
            Self::Client(_) => Direction::ClientToServer,
            Self::Server(_) => Direction::ServerToClient,
        }
    }

    /// Decodes the body of `kind` sent in `direction`; `Ok(None)` for a kind
    /// not defined in that direction.
    ///
    /// # Errors
    ///
    /// Returns the deserializer's error for a malformed body.
    pub fn deserialize_kind<'de, D>(
        kind: Kind,
        direction: Direction,
        deserializer: D,
    ) -> Result<Option<Self>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(match direction {
            Direction::ClientToServer => {
                ClientBody::deserialize_kind(kind, deserializer)?.map(Self::Client)
            }
            Direction::ServerToClient => {
                ServerBody::deserialize_kind(kind, deserializer)?.map(Self::Server)
            }
        })
    }
}

impl Validate for Body {
    fn validate(&self) -> Result<(), Error> {
        match self {
            Self::Client(body) => body.validate(),
            Self::Server(body) => body.validate(),
        }
    }
}

impl Serialize for Body {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Client(body) => body.serialize(serializer),
            Self::Server(body) => body.serialize(serializer),
        }
    }
}

impl From<ClientBody> for Body {
    fn from(body: ClientBody) -> Self {
        Self::Client(body)
    }
}

impl From<ServerBody> for Body {
    fn from(body: ServerBody) -> Self {
        Self::Server(body)
    }
}
