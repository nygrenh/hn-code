//! Provider, profile-routing and model-catalogue codes (append-only).
use crate::prelude::*;

open_code!(
    /// Provider kind of a profile.
    ProviderKindCode { OPENAI = 1 => "openai", OPENROUTER = 2 => "openrouter" }
);
open_code!(
    /// How a profile configures reasoning.
    ReasoningModeCode {
        DEFAULT = 1 => "default",
        OFF = 2 => "off",
        EFFORT = 3 => "effort",
        BUDGET = 4 => "budget",
    }
);
open_code!(
    /// Whether reasoning text is returned by the provider.
    ReasoningVisibilityCode { SHOWN = 1 => "shown", HIDDEN = 2 => "hidden" }
);
open_code!(
    /// Where a profile's context window size came from.
    WindowSourceCode { USER = 1 => "user", CATALOGUE = 2 => "catalogue", SERVER = 3 => "server" }
);
open_code!(
    /// OpenRouter `allow_fallbacks`.
    FallbackPolicyCode { ALLOW = 1 => "allow", DENY = 2 => "deny" }
);
open_code!(
    /// OpenRouter `require_parameters`.
    ParameterPolicyCode { REQUIRE = 1 => "require" }
);
open_code!(
    /// OpenRouter `data_collection`.
    DataCollectionCode { ALLOW = 1 => "allow", DENY = 2 => "deny" }
);
open_code!(
    /// OpenRouter `zdr`.
    RetentionCode { ZERO_RETENTION_ONLY = 1 => "zero_retention_only" }
);
open_code!(
    /// OpenRouter provider quantization.
    QuantizationCode {
        INT4 = 1 => "int4",
        INT8 = 2 => "int8",
        FP4 = 3 => "fp4",
        FP6 = 4 => "fp6",
        FP8 = 5 => "fp8",
        FP16 = 6 => "fp16",
        BF16 = 7 => "bf16",
        FP32 = 8 => "fp32",
        UNKNOWN = 9 => "unknown",
    }
);
open_code!(
    /// OpenRouter provider sort key.
    SortByCode { PRICE = 1 => "price", THROUGHPUT = 2 => "throughput", LATENCY = 3 => "latency" }
);
open_code!(
    /// OpenRouter provider sort partition.
    SortPartitionCode { MODEL = 1 => "model", NONE = 2 => "none" }
);
open_code!(
    /// A request parameter a catalogue model supports.
    ModelParamCode {
        TOOLS = 1 => "tools",
        TOOL_CHOICE = 2 => "tool_choice",
        REASONING = 3 => "reasoning",
        INCLUDE_REASONING = 4 => "include_reasoning",
        TEMPERATURE = 5 => "temperature",
        MAX_TOKENS = 6 => "max_tokens",
        STRUCTURED_OUTPUTS = 7 => "structured_outputs",
        RESPONSE_FORMAT = 8 => "response_format",
        SEED = 9 => "seed",
        TOP_P = 10 => "top_p",
    }
);
open_code!(
    /// An input modality of a catalogue model.
    ModalityCode {
        TEXT = 1 => "text",
        IMAGE = 2 => "image",
        FILE = 3 => "file",
        AUDIO = 4 => "audio",
        VIDEO = 5 => "video",
    }
);
open_code!(
    /// Kind of a catalogue price.
    PriceKind { FREE = 1 => "free", FIXED = 2 => "fixed", DYNAMIC = 3 => "dynamic" }
);
open_code!(
    /// Whether `ListModels` may answer from the cached catalogue.
    RefreshCatalog { CACHED = 1 => "cached", REFRESH = 2 => "refresh" }
);
open_code!(
    /// Whether a catalogue page comes from a snapshot whose refresh failed.
    CatalogStale { FRESH = 1 => "fresh", STALE = 2 => "stale" }
);
open_code!(
    /// Whether paging restarted at the first entry of a newer catalogue.
    PageReset { CONTINUED = 1 => "continued", RESET = 2 => "reset" }
);
open_code!(
    /// Whether a catalogue model always reasons.
    ReasoningRequirement { OPTIONAL = 1 => "optional", MANDATORY = 2 => "mandatory" }
);
open_code!(
    /// Whether a catalogue model accepts a reasoning token budget.
    ReasoningBudgetSupport { UNSUPPORTED = 1 => "unsupported", SUPPORTED = 2 => "supported" }
);
open_code!(
    /// Outcome of listing models through a saved local provider profile.
    LocalModelListStatus {
        LISTED = 1 => "listed",
        UNSUPPORTED = 2 => "unsupported",
        AUTHENTICATION_FAILED = 3 => "authentication_failed",
        UNAVAILABLE = 4 => "unavailable",
        INVALID_RESPONSE = 5 => "invalid_response",
        TIMED_OUT = 6 => "timed_out",
        RATE_LIMITED = 7 => "rate_limited",
    }
);
