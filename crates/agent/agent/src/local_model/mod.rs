use crate::prelude::*;

use std::num::NonZeroU32;

/// Maximum number of entries returned by local model discovery.
pub const MAX_LOCAL_MODELS: usize = 40;

/// One model advertised by a local OpenAI-compatible provider.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct LocalModel {
    id: CatalogModelId,
    context_window_tokens: Option<NonZeroU32>,
}

impl LocalModel {
    /// Validates a model id and an optional positive context-window size.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidResponse`] when the id contains a control
    /// character or the optional context window is zero. No state changes.
    ///
    /// # Panics
    ///
    /// Does not panic.
    pub fn try_new(id: CatalogModelId, context_window_tokens: Option<u32>) -> Result<Self, Error> {
        if id.as_str().chars().any(char::is_control) {
            return Err(agent_err!(
                InvalidResponse,
                "local model id contains a control character"
            ));
        }
        let context_window_tokens = match context_window_tokens {
            Some(tokens) => Some(NonZeroU32::new(tokens).ok_or_else(|| {
                agent_err!(InvalidResponse, "local model context window is zero")
            })?),
            None => None,
        };
        Ok(Self {
            id,
            context_window_tokens,
        })
    }

    /// Provider model id used for routing.
    #[must_use]
    pub const fn id(&self) -> &CatalogModelId {
        &self.id
    }

    /// Positive context-window size, when advertised.
    #[must_use]
    pub const fn context_window_tokens(&self) -> Option<u32> {
        match self.context_window_tokens {
            Some(tokens) => Some(tokens.get()),
            None => None,
        }
    }
}
