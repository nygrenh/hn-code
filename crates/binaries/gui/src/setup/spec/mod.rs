//! What Setup would create from the choices on screen.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::StartBlock;
use client_state::view::ProviderKind;

use crate::launch::NewProfile;

use super::{CANDIDATES, Detect, FoundState, Setup, Source};

/// A profile name from a model id: its last path segment, within the name bound.
pub(crate) fn profile_name(model: &str) -> String {
    let model = model.trim();
    let name = model.rsplit('/').next().unwrap_or(model);
    name.chars()
        .scan(0, |len, c| {
            *len += c.len_utf8();
            (*len <= crate::profiles::MAX_PROFILE_NAME).then_some(c)
        })
        .collect()
}

impl Setup {
    /// The model profile the choices stand for, or why there is none yet.
    pub(crate) fn profile(&self) -> Result<NewProfile, StartBlock> {
        match (self.source, &self.detect) {
            (Source::Found, Detect::Found { index, state }) => match state {
                FoundState::Listed { models, chosen, .. } => {
                    let model = models.get(*chosen).ok_or(StartBlock::NoModel)?;
                    Ok(NewProfile {
                        name: profile_name(&model.id),
                        kind: ProviderKind::OpenAi,
                        model: model.id.clone(),
                        base_url: Some(CANDIDATES[*index].url.to_owned()),
                        context: model.context_window_tokens,
                        secret: self.key.clone(),
                    })
                }
                FoundState::NeedsKey(_) => Err(StartBlock::NoKey),
            },
            (Source::Found, _) => Err(StartBlock::NoModel),
            (Source::Service(kind), _) => {
                let model = self.model.trim();
                let address = self.address.trim();
                if model.is_empty() {
                    return Err(StartBlock::NoModelId);
                }
                let needs_key = kind == ProviderKind::OpenRouter || address.is_empty();
                if needs_key && self.key.is_blank() {
                    return Err(StartBlock::NoKey);
                }
                Ok(NewProfile {
                    name: profile_name(model),
                    kind,
                    model: model.to_owned(),
                    base_url: (kind == ProviderKind::OpenAi && !address.is_empty())
                        .then(|| address.to_owned()),
                    context: None,
                    secret: self.key.clone(),
                })
            }
        }
    }

    /// Why Start is unavailable, if it is.
    pub(crate) fn blocked(&self, ready: bool) -> Option<StartBlock> {
        if self.launch.as_ref().is_some_and(|launch| launch.busy()) {
            return Some(StartBlock::Working);
        }
        if !ready {
            return Some(StartBlock::NoMaster);
        }
        if let Err(block) = self.profile() {
            return Some(block);
        }
        self.folder.is_none().then_some(StartBlock::NoProject)
    }
}
