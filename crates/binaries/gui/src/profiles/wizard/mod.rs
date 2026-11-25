//! Guided creation reuses the profile draft and its final validation.
use crate::prelude::*;

use crate::model::Model;

use super::ProfileForm;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SetupStep {
    Provider,
    Model,
    Review,
}

impl ProfileForm {
    pub(super) fn next(&mut self, model: &Model) {
        if self.adding {
            return;
        }
        self.note = None;
        match self.step {
            Some(SetupStep::Provider) => {
                if self.target(model).is_none() {
                    self.note = Some("Choose a master".into());
                } else if self.kind.is_none() {
                    self.note = Some("Choose a provider".into());
                } else if !self.base_url.trim().is_empty()
                    && !self.base_url.trim().starts_with("https://")
                    && !self.base_url.trim().starts_with("http://")
                {
                    self.note = Some("The base URL must start with http:// or https://".into());
                } else {
                    self.step = Some(SetupStep::Model);
                }
            }
            Some(SetupStep::Model) => {
                if self.name.trim().is_empty() {
                    self.name = self.model.trim().to_owned();
                }
                match self.check(model) {
                    Ok(_) => self.step = Some(SetupStep::Review),
                    Err(reason) => self.note = Some(reason.into()),
                }
            }
            _ => {}
        }
    }

    pub(super) fn back(&mut self) {
        if !self.adding {
            self.step = match self.step {
                Some(SetupStep::Review) => Some(SetupStep::Model),
                Some(SetupStep::Model) => Some(SetupStep::Provider),
                other => other,
            };
            self.note = None;
        }
    }
}
