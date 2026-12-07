#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use std::fmt;

/// Defines a closed name enum `$flag` and its `u32` bit set `$set`.
macro_rules! flag_set {
    (
        $(#[$flag_meta:meta])* enum $flag:ident;
        $(#[$set_meta:meta])* set $set:ident;
        { $( $(#[$variant_meta:meta])* $variant:ident = $bit:literal => $text:literal, )+ }
    ) => {
        $(#[$flag_meta])*
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum $flag {
            $( $(#[$variant_meta])* $variant, )+
        }

        impl $flag {
            /// Every value, in bit order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// Returns the provider's name for the value.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $( Self::$variant => $text, )+
                }
            }

            /// Parses a provider name; `None` for a name hn-code does not know.
            pub fn from_name(name: &str) -> Option<Self> {
                match name {
                    $( $text => Some(Self::$variant), )+
                    _ => None,
                }
            }

            const fn bit(self) -> u32 {
                match self {
                    $( Self::$variant => 1 << $bit, )+
                }
            }
        }

        impl fmt::Display for $flag {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(self.as_str())
            }
        }

        $(#[$set_meta])*
        #[derive(Clone, Copy, Default, Eq, Hash, PartialEq)]
        pub struct $set(u32);

        impl $set {
            /// The empty set.
            pub const EMPTY: Self = Self(0);

            /// Returns the set with `value` added.
            #[must_use]
            pub const fn with(self, value: $flag) -> Self {
                Self(self.0 | value.bit())
            }

            /// Returns whether `value` is in the set.
            pub const fn contains(self, value: $flag) -> bool {
                self.0 & value.bit() != 0
            }

            /// Returns whether every value of `self` is in `other`.
            pub const fn is_subset(self, other: Self) -> bool {
                self.0 & !other.0 == 0
            }

            /// Returns whether the set is empty.
            pub const fn is_empty(self) -> bool {
                self.0 == 0
            }

            /// Returns the values in the set, in bit order.
            pub fn iter(self) -> impl Iterator<Item = $flag> {
                $flag::ALL.iter().copied().filter(move |value| self.contains(*value))
            }
        }

        impl From<$flag> for $set {
            fn from(value: $flag) -> Self {
                Self::EMPTY.with(value)
            }
        }

        impl FromIterator<$flag> for $set {
            fn from_iter<I: IntoIterator<Item = $flag>>(values: I) -> Self {
                values.into_iter().fold(Self::EMPTY, Self::with)
            }
        }

        impl fmt::Debug for $set {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.debug_set().entries(self.iter()).finish()
            }
        }
    };
}

flag_set! {
    /// A request parameter a catalogue model accepts.
    enum ModelParam;
    /// A set of [`ModelParam`]s.
    set SupportedParams;
    {
        /// Tool definitions.
        Tools = 0 => "tools",
        /// Tool choice.
        ToolChoice = 1 => "tool_choice",
        /// Reasoning configuration.
        Reasoning = 2 => "reasoning",
        /// Reasoning text in the response.
        IncludeReasoning = 3 => "include_reasoning",
        /// Sampling temperature.
        Temperature = 4 => "temperature",
        /// Output token limit.
        MaxTokens = 5 => "max_tokens",
        /// JSON-schema constrained output.
        StructuredOutputs = 6 => "structured_outputs",
        /// Response format.
        ResponseFormat = 7 => "response_format",
        /// Sampling seed.
        Seed = 8 => "seed",
        /// Nucleus sampling.
        TopP = 9 => "top_p",
        /// Top-k sampling.
        TopK = 10 => "top_k",
        /// Stop sequences.
        Stop = 11 => "stop",
        /// Frequency penalty.
        FrequencyPenalty = 12 => "frequency_penalty",
        /// Presence penalty.
        PresencePenalty = 13 => "presence_penalty",
    }
}

flag_set! {
    /// An input modality of a catalogue model.
    enum Modality;
    /// A set of [`Modality`] values.
    set ModalitySet;
    {
        /// Text.
        Text = 0 => "text",
        /// Images.
        Image = 1 => "image",
        /// Files such as PDFs.
        File = 2 => "file",
        /// Audio.
        Audio = 3 => "audio",
        /// Video.
        Video = 4 => "video",
    }
}

flag_set! {
    /// A reasoning effort a catalogue model accepts.
    enum ReasoningEffortName;
    /// A set of [`ReasoningEffortName`]s.
    set ReasoningEfforts;
    {
        /// Minimal effort.
        Minimal = 0 => "minimal",
        /// Low effort.
        Low = 1 => "low",
        /// Medium effort.
        Medium = 2 => "medium",
        /// High effort.
        High = 3 => "high",
        /// Extra-high effort.
        XHigh = 4 => "xhigh",
        /// Maximum effort.
        Max = 5 => "max",
    }
}
