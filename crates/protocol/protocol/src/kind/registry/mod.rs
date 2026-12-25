//! The kind registry: one row per kind, used by dispatch and conformance tests.
use crate::prelude::*;

use crate::kind::{FrameFit, KindClass, KindDirection, KindInfo, PushClass};

/// Declares `Kind` constants and the [`KINDS`] table from one list.
macro_rules! kinds {
    ($($konst:ident = $code:literal, $name:literal, $dir:ident, $class:expr, $resp:expr, $fit:ident;)+) => {
        impl Kind {
            $(
                #[doc = concat!("`", $name, "` (", stringify!($code), ").")]
                pub const $konst: Kind = Kind::new($code);
            )+
        }

        /// Every kind defined in protocol v10, in code order.
        pub const KINDS: &[KindInfo] = &[$(KindInfo {
            kind: Kind::$konst,
            name: $name,
            direction: KindDirection::$dir,
            class: $class,
            response: $resp,
            fit: FrameFit::$fit,
        }),+];
    };
}

const BOOT: KindClass = KindClass::Bootstrap;
const REQ: KindClass = KindClass::Request;
const RESP: KindClass = KindClass::Response;
const NOTICE: KindClass = KindClass::Notice;
const DURABLE: KindClass = KindClass::Push(PushClass::Durable);
const STATE: KindClass = KindClass::Push(PushClass::State);
const EPHEMERAL: KindClass = KindClass::Push(PushClass::Ephemeral);
const CONTROL: KindClass = KindClass::Push(PushClass::Control);

/// Kinds reserved without a body: workspace reads (gate G6, S3-2 §3.10).
pub const RESERVED_KINDS: &[Kind] = &[
    Kind::new(0x0A01),
    Kind::new(0x0A02),
    Kind::new(0x0A03),
    Kind::new(0x0A04),
    Kind::new(0x0A05),
    Kind::new(0x0A06),
];

kinds! {
    HELLO = 0x0001, "Hello", ClientToServer, BOOT, Some(Kind::WELCOME), Bounded;
    WELCOME = 0x0002, "Welcome", ServerToClient, BOOT, None, Bounded;
    REJECT = 0x0003, "Reject", ServerToClient, BOOT, None, Bounded;
    PING = 0x0004, "Ping", ClientToServer, REQ, Some(Kind::PONG), Bounded;
    PONG = 0x0005, "Pong", ServerToClient, RESP, None, Bounded;
    GOODBYE = 0x0006, "Goodbye", Both, NOTICE, None, Bounded;
    CANCEL_REQUEST = 0x0007, "CancelRequest", ClientToServer, NOTICE, None, Bounded;
    GET_MASTER_INFO = 0x0008, "GetMasterInfo", ClientToServer, REQ, Some(Kind::MASTER_INFO), Bounded;
    MASTER_INFO = 0x0009, "MasterInfo", ServerToClient, RESP, None, Encoded;
    ERROR = 0x00FF, "Error", ServerToClient, KindClass::Error, None, Bounded;

    PAIR = 0x0101, "Pair", ClientToServer, REQ, Some(Kind::PAIRED), Bounded;
    PAIRED = 0x0102, "Paired", ServerToClient, RESP, None, Bounded;
    CREATE_INVITE = 0x0103, "CreateInvite", ClientToServer, REQ, Some(Kind::INVITE_CREATED), Bounded;
    INVITE_CREATED = 0x0104, "InviteCreated", ServerToClient, RESP, None, Bounded;
    LIST_INVITES = 0x0105, "ListInvites", ClientToServer, REQ, Some(Kind::INVITE_LIST), Bounded;
    INVITE_LIST = 0x0106, "InviteList", ServerToClient, RESP, None, Bounded;
    REVOKE_INVITE = 0x0107, "RevokeInvite", ClientToServer, REQ, Some(Kind::INVITE_REVOKED), Bounded;
    INVITE_REVOKED = 0x0108, "InviteRevoked", ServerToClient, RESP, None, Bounded;
    LIST_DEVICES = 0x0109, "ListDevices", ClientToServer, REQ, Some(Kind::DEVICE_LIST), Bounded;
    DEVICE_LIST = 0x010A, "DeviceList", ServerToClient, RESP, None, Encoded;
    RENAME_DEVICE = 0x010B, "RenameDevice", ClientToServer, REQ, Some(Kind::DEVICE_UPDATED), Bounded;
    DEVICE_UPDATED = 0x010C, "DeviceUpdated", ServerToClient, RESP, None, Bounded;
    REVOKE_DEVICE = 0x010D, "RevokeDevice", ClientToServer, REQ, Some(Kind::DEVICE_UPDATED), Bounded;

    LIST_PROJECTS = 0x0201, "ListProjects", ClientToServer, REQ, Some(Kind::PROJECT_LIST), Bounded;
    PROJECT_LIST = 0x0202, "ProjectList", ServerToClient, RESP, None, Encoded;
    REGISTER_PROJECT = 0x0203, "RegisterProject", ClientToServer, REQ, Some(Kind::PROJECT_UPDATED), Bounded;
    PROJECT_UPDATED = 0x0204, "ProjectUpdated", ServerToClient, RESP, None, Bounded;
    UPDATE_PROJECT = 0x0205, "UpdateProject", ClientToServer, REQ, Some(Kind::PROJECT_UPDATED), Bounded;
    ARCHIVE_PROJECT = 0x0207, "ArchiveProject", ClientToServer, REQ, Some(Kind::PROJECT_UPDATED), Bounded;
    CREATE_SESSION = 0x0209, "CreateSession", ClientToServer, REQ, Some(Kind::SESSION_UPDATED), Bounded;
    SESSION_UPDATED = 0x020A, "SessionUpdated", ServerToClient, RESP, None, Bounded;
    RENAME_SESSION = 0x020B, "RenameSession", ClientToServer, REQ, Some(Kind::SESSION_UPDATED), Bounded;
    ARCHIVE_SESSION = 0x020D, "ArchiveSession", ClientToServer, REQ, Some(Kind::SESSION_UPDATED), Bounded;
    UNARCHIVE_SESSION = 0x020F, "UnarchiveSession", ClientToServer, REQ, Some(Kind::SESSION_UPDATED), Bounded;
    DELETE_SESSION = 0x0211, "DeleteSession", ClientToServer, REQ, Some(Kind::SESSION_DELETED), Bounded;
    SESSION_DELETED = 0x0212, "SessionDeleted", ServerToClient, RESP, None, Bounded;
    LIST_SESSIONS = 0x0213, "ListSessions", ClientToServer, REQ, Some(Kind::SESSION_PAGE), Bounded;
    SESSION_PAGE = 0x0214, "SessionPage", ServerToClient, RESP, None, Encoded;
    SEARCH_SESSIONS = 0x0215, "SearchSessions", ClientToServer, REQ, Some(Kind::SESSION_PAGE), Bounded;
    GET_SESSION = 0x0217, "GetSession", ClientToServer, REQ, Some(Kind::SESSION_DETAIL), Bounded;
    SESSION_DETAIL = 0x0218, "SessionDetail", ServerToClient, RESP, None, Encoded;
    REOPEN_SESSION = 0x0219, "ReopenSession", ClientToServer, REQ, Some(Kind::SESSION_UPDATED), Bounded;
    GET_SESSION_POLICY = 0x021B, "GetSessionPolicy", ClientToServer, REQ, Some(Kind::SESSION_POLICY_INFO), Bounded;
    SESSION_POLICY_INFO = 0x021C, "SessionPolicyInfo", ServerToClient, RESP, None, Encoded;
    UNARCHIVE_PROJECT = 0x021D, "UnarchiveProject", ClientToServer, REQ, Some(Kind::PROJECT_UPDATED), Bounded;
    GET_SESSION_DEFAULTS = 0x021E, "GetSessionDefaults", ClientToServer, REQ, Some(Kind::SESSION_DEFAULTS_INFO), Bounded;
    SESSION_DEFAULTS_INFO = 0x021F, "SessionDefaultsInfo", ServerToClient, RESP, None, Bounded;
    SET_SESSION_DEFAULTS = 0x0220, "SetSessionDefaults", ClientToServer, REQ, Some(Kind::SESSION_DEFAULTS_INFO), Bounded;
    GET_PROJECT_ENVIRONMENT = 0x0221, "GetProjectEnvironment", ClientToServer, REQ, Some(Kind::PROJECT_ENVIRONMENT_INFO), Bounded;
    PROJECT_ENVIRONMENT_INFO = 0x0222, "ProjectEnvironmentInfo", ServerToClient, RESP, None, Bounded;
    CONFIGURE_ENVIRONMENT = 0x0223, "ConfigureEnvironment", ClientToServer, REQ, Some(Kind::PROJECT_ENVIRONMENT_INFO), Bounded;
    INSPECT_ENVIRONMENT = 0x0224, "InspectEnvironment", ClientToServer, REQ, Some(Kind::ENVIRONMENT_SOURCE), Bounded;
    ENVIRONMENT_SOURCE = 0x0225, "EnvironmentSource", ServerToClient, RESP, None, Bounded;
    CAPTURE_ENVIRONMENT = 0x0226, "CaptureEnvironment", ClientToServer, REQ, Some(Kind::PROJECT_ENVIRONMENT_INFO), Bounded;
    CANCEL_ENVIRONMENT_CAPTURE = 0x0227, "CancelEnvironmentCapture", ClientToServer, REQ, Some(Kind::PROJECT_ENVIRONMENT_INFO), Bounded;
    ACTIVATE_ENVIRONMENT = 0x0228, "ActivateEnvironment", ClientToServer, REQ, Some(Kind::PROJECT_ENVIRONMENT_INFO), Bounded;
    CLEAR_ENVIRONMENT = 0x0229, "ClearEnvironment", ClientToServer, REQ, Some(Kind::PROJECT_ENVIRONMENT_INFO), Bounded;

    LIST_PROFILES = 0x0301, "ListProfiles", ClientToServer, REQ, Some(Kind::PROFILE_LIST), Bounded;
    PROFILE_LIST = 0x0302, "ProfileList", ServerToClient, RESP, None, Encoded;
    ADD_PROFILE = 0x0303, "AddProfile", ClientToServer, REQ, Some(Kind::PROFILE_UPDATED), Bounded;
    PROFILE_UPDATED = 0x0304, "ProfileUpdated", ServerToClient, RESP, None, Bounded;
    UPDATE_PROFILE = 0x0305, "UpdateProfile", ClientToServer, REQ, Some(Kind::PROFILE_UPDATED), Bounded;
    SET_PROFILE_SECRET = 0x0307, "SetProfileSecret", ClientToServer, REQ, Some(Kind::PROFILE_UPDATED), Bounded;
    REMOVE_PROFILE = 0x0309, "RemoveProfile", ClientToServer, REQ, Some(Kind::PROFILE_REMOVED), Bounded;
    PROFILE_REMOVED = 0x030A, "ProfileRemoved", ServerToClient, RESP, None, Bounded;
    LIST_MODELS = 0x030B, "ListModels", ClientToServer, REQ, Some(Kind::MODEL_PAGE), Bounded;
    MODEL_PAGE = 0x030C, "ModelPage", ServerToClient, RESP, None, Encoded;
    LIST_LOCAL_MODELS = 0x030D, "ListLocalModels", ClientToServer, REQ, Some(Kind::LOCAL_MODELS), Bounded;
    LOCAL_MODELS = 0x030E, "LocalModels", ServerToClient, RESP, None, Encoded;
    PROBE_LOCAL_MODELS = 0x030F, "ProbeLocalModels", ClientToServer, REQ, Some(Kind::PROBED_LOCAL_MODELS), Bounded;
    PROBED_LOCAL_MODELS = 0x0310, "ProbedLocalModels", ServerToClient, RESP, None, Encoded;
    SET_MODEL_SERVER = 0x0311, "SetModelServer", ClientToServer, REQ, Some(Kind::MODEL_SERVER_INFO), Bounded;
    MODEL_SERVER_INFO = 0x0312, "ModelServerInfo", ServerToClient, RESP, None, Bounded;

    ENQUEUE_TURN = 0x0401, "EnqueueTurn", ClientToServer, REQ, Some(Kind::ENQUEUED), Bounded;
    ENQUEUED = 0x0402, "Enqueued", ServerToClient, RESP, None, Bounded;
    ENQUEUE_REGENERATE = 0x0403, "EnqueueRegenerate", ClientToServer, REQ, Some(Kind::ENQUEUED), Bounded;
    ENQUEUE_EDIT_AND_RESEND = 0x0405, "EnqueueEditAndResend", ClientToServer, REQ, Some(Kind::ENQUEUED), Bounded;
    ENQUEUE_RETRY = 0x0407, "EnqueueRetry", ClientToServer, REQ, Some(Kind::ENQUEUED), Bounded;
    ENQUEUE_SET_ACTIVE_BRANCH = 0x0409, "EnqueueSetActiveBranch", ClientToServer, REQ, Some(Kind::ENQUEUED), Bounded;
    ENQUEUE_SET_POLICY = 0x040B, "EnqueueSetPolicy", ClientToServer, REQ, Some(Kind::ENQUEUED), Bounded;
    ENQUEUE_EXECUTE = 0x040D, "EnqueueExecute", ClientToServer, REQ, Some(Kind::ENQUEUED), Encoded;
    ENQUEUE_GENERATE_TITLE = 0x0413, "EnqueueGenerateTitle", ClientToServer, REQ, Some(Kind::ENQUEUED), Bounded;
    ENQUEUE_SUMMARISE = 0x0415, "EnqueueSummarise", ClientToServer, REQ, Some(Kind::ENQUEUED), Bounded;
    ENQUEUE_SELECT_CONTEXT_ROOT = 0x0417, "EnqueueSelectContextRoot", ClientToServer, REQ, Some(Kind::ENQUEUED), Bounded;
    MOVE_QUEUE_ITEM = 0x0421, "MoveQueueItem", ClientToServer, REQ, Some(Kind::QUEUE_ITEM_EDITED), Bounded;
    QUEUE_ITEM_EDITED = 0x0422, "QueueItemEdited", ServerToClient, RESP, None, Bounded;
    REPLACE_QUEUE_ITEM = 0x0423, "ReplaceQueueItem", ClientToServer, REQ, Some(Kind::QUEUE_ITEM_EDITED), Bounded;
    SET_QUEUE_ITEM_OPTIONS = 0x0425, "SetQueueItemOptions", ClientToServer, REQ, Some(Kind::QUEUE_ITEM_EDITED), Bounded;
    CANCEL_QUEUE_ITEM = 0x0427, "CancelQueueItem", ClientToServer, REQ, Some(Kind::QUEUE_ITEM_EDITED), Bounded;
    STOP = 0x0431, "Stop", ClientToServer, REQ, Some(Kind::STOP_ACCEPTED), Bounded;
    STOP_ACCEPTED = 0x0432, "StopAccepted", ServerToClient, RESP, None, Encoded;
    LIST_QUEUE = 0x0441, "ListQueue", ClientToServer, REQ, Some(Kind::QUEUE_PAGE), Bounded;
    QUEUE_PAGE = 0x0442, "QueuePage", ServerToClient, RESP, None, Encoded;
    GET_WORK_ITEM = 0x0443, "GetWorkItem", ClientToServer, REQ, Some(Kind::WORK_ITEM_DETAIL), Bounded;
    WORK_ITEM_DETAIL = 0x0444, "WorkItemDetail", ServerToClient, RESP, None, Encoded;

    RESPOND_APPROVAL = 0x0501, "RespondApproval", ClientToServer, REQ, Some(Kind::APPROVAL_RESPONDED), Bounded;
    APPROVAL_RESPONDED = 0x0502, "ApprovalResponded", ServerToClient, RESP, None, Bounded;
    LIST_APPROVALS = 0x0503, "ListApprovals", ClientToServer, REQ, Some(Kind::APPROVAL_LIST), Bounded;
    APPROVAL_LIST = 0x0504, "ApprovalList", ServerToClient, RESP, None, Encoded;
    READ_TOOL_ARGS = 0x0505, "ReadToolArgs", ClientToServer, REQ, Some(Kind::TOOL_ARGS), Bounded;
    TOOL_ARGS = 0x0506, "ToolArgs", ServerToClient, RESP, None, Bounded;
    READ_CHILDREN = 0x0507, "ReadChildren", ClientToServer, REQ, Some(Kind::CHILDREN_PAGE), Bounded;
    CHILDREN_PAGE = 0x0508, "ChildrenPage", ServerToClient, RESP, None, Encoded;
    READ_SCRIPTS = 0x0509, "ReadScripts", ClientToServer, REQ, Some(Kind::SCRIPTS_PAGE), Bounded;
    SCRIPTS_PAGE = 0x050A, "ScriptsPage", ServerToClient, RESP, None, Encoded;
    READ_OPEN_SCRIPT = 0x050B, "ReadOpenScript", ClientToServer, REQ, Some(Kind::OPEN_SCRIPT_PAGE), Bounded;
    OPEN_SCRIPT_PAGE = 0x050C, "OpenScriptPage", ServerToClient, RESP, None, Encoded;
    RESPOND_PLAN = 0x050D, "RespondPlan", ClientToServer, REQ, Some(Kind::PLAN_RESPONDED), Bounded;
    PLAN_RESPONDED = 0x050E, "PlanResponded", ServerToClient, RESP, None, Bounded;
    RESPOND_SUMMARY_CHOICE = 0x050F, "RespondSummaryChoice", ClientToServer, REQ, Some(Kind::SUMMARY_CHOICE_RESPONDED), Bounded;
    SUMMARY_CHOICE_RESPONDED = 0x0510, "SummaryChoiceResponded", ServerToClient, RESP, None, Bounded;
    READ_SUMMARY_CHOICE = 0x0511, "ReadSummaryChoice", ClientToServer, REQ, Some(Kind::SUMMARY_CHOICE_INFO), Bounded;
    SUMMARY_CHOICE_INFO = 0x0512, "SummaryChoiceInfo", ServerToClient, RESP, None, Bounded;

    SUBSCRIBE_SESSION_LIST = 0x0601, "SubscribeSessionList", ClientToServer, REQ, Some(Kind::SUBSCRIBED), Bounded;
    SUBSCRIBE_SESSION = 0x0602, "SubscribeSession", ClientToServer, REQ, Some(Kind::SUBSCRIBED), Bounded;
    SUBSCRIBE_QUEUE = 0x0603, "SubscribeQueue", ClientToServer, REQ, Some(Kind::SUBSCRIBED), Bounded;
    SUBSCRIBE_ATTENTION = 0x0604, "SubscribeAttention", ClientToServer, REQ, Some(Kind::SUBSCRIBED), Bounded;
    SUBSCRIBED = 0x0610, "Subscribed", ServerToClient, RESP, None, Bounded;
    UNSUBSCRIBE = 0x0611, "Unsubscribe", ClientToServer, REQ, Some(Kind::UNSUBSCRIBED), Bounded;
    UNSUBSCRIBED = 0x0612, "Unsubscribed", ServerToClient, RESP, None, Bounded;

    SESSION_EVENTS = 0x0701, "SessionEvents", ServerToClient, DURABLE, None, Encoded;
    LIVE = 0x0702, "Live", ServerToClient, DURABLE, None, Bounded;
    SESSION_LIST_SNAPSHOT_PAGE = 0x0703, "SessionListSnapshotPage", ServerToClient, DURABLE, None, Encoded;
    SESSION_LIST_CHANGES = 0x0704, "SessionListChanges", ServerToClient, DURABLE, None, Encoded;
    QUEUE_SNAPSHOT_PAGE = 0x0705, "QueueSnapshotPage", ServerToClient, DURABLE, None, Encoded;
    QUEUE_CHANGES = 0x0706, "QueueChanges", ServerToClient, DURABLE, None, Encoded;
    ATTENTION_SNAPSHOT_PAGE = 0x0707, "AttentionSnapshotPage", ServerToClient, DURABLE, None, Encoded;
    ATTENTION_CHANGES = 0x0708, "AttentionChanges", ServerToClient, DURABLE, None, Encoded;
    SESSION_STATUS_PUSH = 0x0709, "SessionStatusPush", ServerToClient, STATE, None, Bounded;
    CONTEXT_USAGE_PUSH = 0x070A, "ContextUsagePush", ServerToClient, STATE, None, Bounded;
    SUBSCRIPTION_RESET = 0x070E, "SubscriptionReset", ServerToClient, CONTROL, None, Bounded;
    SUBSCRIPTION_ENDED = 0x070F, "SubscriptionEnded", ServerToClient, CONTROL, None, Bounded;

    BLOCK_SNAPSHOT = 0x0801, "BlockSnapshot", ServerToClient, EPHEMERAL, None, Bounded;
    BLOCK_DELTA = 0x0802, "BlockDelta", ServerToClient, EPHEMERAL, None, Bounded;
    TOOL_ARGS_DELTA = 0x0803, "ToolArgsDelta", ServerToClient, EPHEMERAL, None, Bounded;
    TOOL_OUTPUT_DELTA = 0x0804, "ToolOutputDelta", ServerToClient, EPHEMERAL, None, Bounded;
    TURN_PROGRESS = 0x0805, "TurnProgress", ServerToClient, STATE, None, Bounded;
    DELTA_GAP = 0x0806, "DeltaGap", ServerToClient, CONTROL, None, Bounded;
    SUMMARY_PROGRESS = 0x0807, "SummaryProgress", ServerToClient, STATE, None, Bounded;

    READ_BLOB = 0x0901, "ReadBlob", ClientToServer, REQ, Some(Kind::BLOB_CHUNK), Bounded;
    BLOB_CHUNK = 0x0902, "BlobChunk", ServerToClient, RESP, None, Bounded;
    PUT_BLOB_BEGIN = 0x0903, "PutBlobBegin", ClientToServer, REQ, Some(Kind::PUT_BLOB_READY), Bounded;
    PUT_BLOB_READY = 0x0904, "PutBlobReady", ServerToClient, RESP, None, Bounded;
    PUT_BLOB_CHUNK = 0x0905, "PutBlobChunk", ClientToServer, REQ, Some(Kind::PUT_BLOB_ACK), Bounded;
    PUT_BLOB_ACK = 0x0906, "PutBlobAck", ServerToClient, RESP, None, Bounded;
    PUT_BLOB_FINISH = 0x0907, "PutBlobFinish", ClientToServer, REQ, Some(Kind::BLOB_STORED), Bounded;
    BLOB_STORED = 0x0908, "BlobStored", ServerToClient, RESP, None, Bounded;
    PUT_BLOB_ABORT = 0x0909, "PutBlobAbort", ClientToServer, REQ, Some(Kind::PUT_BLOB_ABORTED), Bounded;
    PUT_BLOB_ABORTED = 0x090A, "PutBlobAborted", ServerToClient, RESP, None, Bounded;
    LIST_SCRATCH = 0x090B, "ListScratch", ClientToServer, REQ, Some(Kind::SCRATCH_PAGE), Bounded;
    SCRATCH_PAGE = 0x090C, "ScratchPage", ServerToClient, RESP, None, Encoded;
    READ_SCRATCH = 0x090D, "ReadScratch", ClientToServer, REQ, Some(Kind::SCRATCH_CHUNK), Bounded;
    SCRATCH_CHUNK = 0x090E, "ScratchChunk", ServerToClient, RESP, None, Bounded;
}
