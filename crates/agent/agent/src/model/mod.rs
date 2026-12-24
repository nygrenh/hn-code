use crate::prelude::*;

use base::{BoxFuture, BoxStream};
use money_base::PicoUsd;
use runtime_base::CancellationToken;

/// The kind of a streamed content block.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum BlockKind {
    /// Assistant text.
    Text,
    /// Model reasoning.
    Thinking,
}

/// Position of a content block within one model round, strictly increasing.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct BlockIndex(u32);

impl BlockIndex {
    /// Wraps a block position.
    pub const fn new(index: u32) -> Self {
        Self(index)
    }

    /// Returns the block position.
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl From<u32> for BlockIndex {
    fn from(index: u32) -> Self {
        Self(index)
    }
}

/// Why a model round ended.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FinishReason {
    /// The model finished its reply.
    EndTurn,
    /// The model wants the requested tool calls executed.
    ToolUse,
    /// The output token limit cut the reply.
    MaxTokens,
    /// A provider content filter cut the reply.
    ContentFilter,
    /// The provider gave another reason.
    Other,
}

/// Token counts and cost for one model round. A passive record; missing
/// counters are zero and unreported costs are `None`.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct TokenUsage {
    /// Input tokens, including cached ones.
    pub input: u64,
    /// Output tokens, including reasoning ones.
    pub output: u64,
    /// Reasoning tokens.
    pub reasoning: u64,
    /// Input tokens served from the provider's cache.
    pub cache_read: u64,
    /// Input tokens written to the provider's cache.
    pub cache_write: u64,
    /// Amount the provider billed for the round.
    pub cost: Option<PicoUsd>,
    /// Amount the upstream provider charged, when a router reports it (BYOK).
    pub upstream_cost: Option<PicoUsd>,
}

/// One event of a streamed model round. See [`ModelProvider::stream`] for ordering.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ModelEvent {
    /// A content block opens, closing any open block.
    BlockStart {
        /// Block position.
        index: BlockIndex,
        /// Block kind.
        kind: BlockKind,
    },
    /// Text for the open [`BlockKind::Text`] block.
    TextDelta {
        /// Block position.
        index: BlockIndex,
        /// Non-empty text fragment.
        text: String,
    },
    /// Text for the open [`BlockKind::Thinking`] block.
    ThinkingDelta {
        /// Block position.
        index: BlockIndex,
        /// Non-empty text fragment.
        text: String,
    },
    /// The model requests a tool call, closing any open block.
    ToolCallStart {
        /// Provider-assigned correlation id.
        call_id: ProviderCallId,
        /// Requested tool. Not checked against the offered tools.
        name: ToolName,
    },
    /// A fragment of the call's JSON argument text.
    ///
    /// Fragments concatenate to the provider's exact text, which may not be
    /// valid JSON (for example after [`FinishReason::MaxTokens`]).
    ToolArgsDelta {
        /// Call the fragment belongs to.
        call_id: ProviderCallId,
        /// Non-empty argument fragment.
        json: String,
    },
    /// All arguments of the call have arrived.
    ToolCallEnd {
        /// Call that ended.
        call_id: ProviderCallId,
    },
    /// A tool call was cut off before its id and name arrived. Only before
    /// [`FinishReason::MaxTokens`] or [`FinishReason::ContentFilter`].
    ToolCallCut,
    /// The model and upstream provider that actually served the round.
    Served {
        /// Model that served the round.
        model: ServedModel,
        /// Upstream provider, when a router reports it.
        provider: Option<ServedProvider>,
    },
    /// Opaque state the provider needs back with this round's assistant message.
    ReplayState(ReplayState),
    /// Token counts for the round.
    Usage(TokenUsage),
    /// The round ended; always the last event.
    Finish {
        /// Why it ended.
        reason: FinishReason,
    },
}

impl ModelEvent {
    /// Bytes of reply text and tool arguments this event carries.
    pub const fn text_bytes(&self) -> usize {
        match self {
            Self::TextDelta { text, .. } | Self::ThinkingDelta { text, .. } => text.len(),
            Self::ToolArgsDelta { json, .. } => json.len(),
            Self::BlockStart { .. }
            | Self::ToolCallStart { .. }
            | Self::ToolCallEnd { .. }
            | Self::ToolCallCut
            | Self::Served { .. }
            | Self::ReplayState(_)
            | Self::Usage(_)
            | Self::Finish { .. } => 0,
        }
    }
}

/// Whether a provider needs earlier thinking blocks sent back.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ReasoningReplay {
    /// Context assembly leaves thinking blocks out.
    NotRequired,
    /// Context assembly includes thinking blocks.
    Required,
}

/// What a provider supports. A passive record.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ProviderCaps {
    /// Whether tools in a [`ChatRequest`] are offered to the model.
    pub tool_calls: bool,
    /// Whether [`ModelEvent::ThinkingDelta`] can occur.
    pub thinking: bool,
    /// Whether earlier thinking must be replayed.
    pub reasoning_replay: ReasoningReplay,
    /// The [`ReplayState`] format this provider emits and accepts back, if any.
    ///
    /// Context assembly attaches a round's state only when its format matches.
    pub replay_format: Option<ReplayFormat>,
}

/// Streaming model port. An open, object-safe trait: providers are adapters.
///
/// A provider that cannot stream emits one block with one delta.
pub trait ModelProvider: Send + Sync {
    /// Lists models that can be selected from a local provider endpoint.
    ///
    /// `None` means that this provider does not support local discovery or is
    /// configured for a non-local endpoint. `Some` is in provider order and
    /// contains at most [`MAX_LOCAL_MODELS`] entries; an empty list means the
    /// endpoint supports discovery but currently advertises no models.
    ///
    /// # Deadlines
    ///
    /// This method enforces no deadline. The caller owns the deadline and may
    /// drop the future when it expires.
    ///
    /// # Cancellation
    ///
    /// Dropping the future aborts any request and body read. If `cancel` fires
    /// while I/O is pending, the future returns [`ErrorKind::Cancelled`]. The
    /// operation is read-only and commits no state; parsing is bounded and
    /// synchronous after the response body has been read.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Authentication`] for rejected credentials,
    /// [`ErrorKind::Billing`] when the provider account cannot pay,
    /// [`ErrorKind::RateLimited`] for provider rate limits,
    /// [`ErrorKind::InvalidRequest`] when the provider rejects the request,
    /// [`ErrorKind::ModelUnavailable`] when the provider reports that model ids
    /// are unavailable, [`ErrorKind::InvalidResponse`] for malformed or
    /// oversized lists or a missing local discovery endpoint,
    /// [`ErrorKind::Transport`] or [`ErrorKind::Timeout`] for network failures,
    /// [`ErrorKind::Unavailable`] for provider failures, and
    /// [`ErrorKind::Cancelled`] when cancellation wins. No state changes.
    ///
    /// # Panics
    ///
    /// Implementations must not panic on provider input or I/O failure.
    fn local_models<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<Option<Vec<LocalModel>>, Error>> {
        Box::pin(async { Ok(None) })
    }

    /// Streams one model round.
    ///
    /// The stream is lazy: no request is made before the first poll. Ordering:
    ///
    /// - Blocks never overlap. A block closes at the next `BlockStart`,
    ///   `ToolCallStart`, `Usage` or `Finish`; its deltas follow its `BlockStart`.
    /// - Tool calls may overlap each other and later blocks. Each runs
    ///   `ToolCallStart`, `ToolArgsDelta`*, `ToolCallEnd`, all before `Usage`.
    /// - `Served` and `ReplayState` each occur at most once, before `Usage`
    ///   and `Finish`; they neither open nor close a block.
    /// - `Usage` occurs at most once, right before `Finish`.
    /// - The stream ends after exactly one of `Finish` or an error.
    ///
    /// # Deadlines
    ///
    /// None are enforced here. The caller bounds each poll by
    /// `provider_first_event` or `provider_idle`, and the whole round by
    /// `provider_call_max`, and drops the stream on expiry.
    ///
    /// # Cancellation
    ///
    /// Dropping the stream aborts the request and any owned task; no work is
    /// detached. When `cancel` fires, the stream yields
    /// [`ErrorKind::Cancelled`] and ends. Either way the provider may already
    /// have accepted the request. This port commits no hn-code state.
    ///
    /// # Errors
    ///
    /// Yields a semantic [`ErrorKind`] with its source chain, as the last item.
    /// Implementations do not retry: output may already be delivered, so
    /// retrying is the caller's decision.
    ///
    /// # Panics
    ///
    /// Implementations must not panic on provider input or I/O failure.
    fn stream<'a>(
        &'a self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> BoxStream<'a, Result<ModelEvent, Error>>;

    /// Returns what this provider supports. Does not block.
    fn capabilities(&self) -> ProviderCaps;
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn ModelProvider>();
    assert_send_sync::<ModelEvent>();
    assert_send_sync::<ProviderCaps>();
};
