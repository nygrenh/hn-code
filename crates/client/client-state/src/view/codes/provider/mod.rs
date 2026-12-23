//! Provider, profile-routing and model-catalogue codes.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module only declares codes"
)]
use crate::prelude::*;

view_code!(
    /// Provider kind of a profile.
    ProviderKind { OpenAi = 1 => "openai", OpenRouter = 2 => "openrouter" }
);
view_code!(
    /// Whether reasoning text is returned by the provider.
    ReasoningVisibility { Shown = 1 => "shown", Hidden = 2 => "hidden" }
);
view_code!(
    /// Where a profile's context window size came from.
    WindowSource { User = 1 => "user", Catalogue = 2 => "catalogue", Server = 3 => "server" }
);
view_code!(
    /// OpenRouter `allow_fallbacks`.
    FallbackPolicy { Allow = 1 => "allow", Deny = 2 => "deny" }
);
view_code!(
    /// OpenRouter `require_parameters`.
    ParameterPolicy { Require = 1 => "require" }
);
view_code!(
    /// OpenRouter `data_collection`.
    DataCollection { Allow = 1 => "allow", Deny = 2 => "deny" }
);
view_code!(
    /// OpenRouter `zdr`.
    Retention { ZeroRetentionOnly = 1 => "zero_retention_only" }
);
view_code!(
    /// OpenRouter provider quantization; `NotReported` is OpenRouter's `unknown`.
    Quantization {
        Int4 = 1 => "int4",
        Int8 = 2 => "int8",
        Fp4 = 3 => "fp4",
        Fp6 = 4 => "fp6",
        Fp8 = 5 => "fp8",
        Fp16 = 6 => "fp16",
        Bf16 = 7 => "bf16",
        Fp32 = 8 => "fp32",
        NotReported = 9 => "unknown",
    }
);
view_code!(
    /// OpenRouter provider sort key.
    SortBy { Price = 1 => "price", Throughput = 2 => "throughput", Latency = 3 => "latency" }
);
view_code!(
    /// OpenRouter provider sort partition.
    SortPartition { Model = 1 => "model", None = 2 => "none" }
);
view_code!(
    /// A request parameter a catalogue model supports.
    ModelParam {
        Tools = 1 => "tools",
        ToolChoice = 2 => "tool_choice",
        Reasoning = 3 => "reasoning",
        IncludeReasoning = 4 => "include_reasoning",
        Temperature = 5 => "temperature",
        MaxTokens = 6 => "max_tokens",
        StructuredOutputs = 7 => "structured_outputs",
        ResponseFormat = 8 => "response_format",
        Seed = 9 => "seed",
        TopP = 10 => "top_p",
    }
);
view_code!(
    /// An input modality of a catalogue model.
    Modality {
        Text = 1 => "text",
        Image = 2 => "image",
        File = 3 => "file",
        Audio = 4 => "audio",
        Video = 5 => "video",
    }
);
view_code!(
    /// Whether a catalogue page comes from a snapshot whose refresh failed.
    CatalogFreshness { Fresh = 1 => "fresh", Stale = 2 => "stale" }
);
view_code!(
    /// Whether paging restarted at the first entry of a newer catalogue.
    PageReset { Continued = 1 => "continued", Reset = 2 => "reset" }
);
view_code!(
    /// Whether a catalogue model always reasons.
    ReasoningRequirement { Optional = 1 => "optional", Mandatory = 2 => "mandatory" }
);
view_code!(
    /// Whether a catalogue model accepts a reasoning token budget.
    ReasoningBudgetSupport { Unsupported = 1 => "unsupported", Supported = 2 => "supported" }
);
view_code!(
    /// Outcome of model discovery through a saved local provider profile.
    LocalModelListStatus {
        Listed = 1 => "listed",
        Unsupported = 2 => "unsupported",
        AuthenticationFailed = 3 => "authentication_failed",
        Unavailable = 4 => "unavailable",
        InvalidResponse = 5 => "invalid_response",
        TimedOut = 6 => "timed_out",
        RateLimited = 7 => "rate_limited",
    }
);
