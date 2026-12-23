//! The context window while the model, its address or its provider change in the form.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{ContextWindow, ModelTarget, ProviderKind, WindowSource};

use super::ProfileForm;

impl ProfileForm {
    fn model_target(&self) -> ModelTarget {
        ModelTarget::new(&self.model, Some(&self.base_url))
    }

    /// Applies `change` to the model or its address and adjusts the context window;
    /// `reported` is the size known for the new model.
    pub(super) fn retarget(
        &mut self,
        reported: Option<ContextWindow>,
        change: impl FnOnce(&mut Self),
    ) {
        let before = self.model_target();
        let current = self.params.window();
        change(self);
        let after = self.model_target();
        let next = before.window_after(&after, current, reported);
        if next != current {
            self.dropped_window = match next {
                None => current.map(|window| (before, window)),
                Some(_) => None,
            };
            self.show_window(next);
        } else if self.params.context_window.trim().is_empty()
            && let Some((_, window)) = self.dropped_window.take_if(|(from, _)| *from == after)
        {
            self.show_window(Some(window));
        }
    }

    /// Changes the provider; a size reported by the old one goes.
    pub(super) fn change_kind(&mut self, kind: ProviderKind) {
        if self.kind != Some(kind) && self.params.window_source != WindowSource::User {
            self.show_window(None);
        }
        self.kind = Some(kind);
    }

    /// Forgets what the local server reported, including the size taken from it.
    pub(super) fn clear_automatic_context(&mut self) {
        if self.params.window_source == WindowSource::Server {
            self.show_window(None);
        }
        self.reported_context = None;
        self.dropped_window = None;
    }

    fn show_window(&mut self, window: Option<ContextWindow>) {
        self.params.set_window(window);
        self.limits_from_catalogue =
            window.is_some_and(|window| window.source == WindowSource::Catalogue);
    }
}
