//! Finding a model server beside the master and reading its models.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{
    ClientEvent, Intent, IntentReply, IntentStatus, LocalModelListStatus, NINFER_LOCAL_BASE_URL,
    SecretBytes,
};

use crate::app::App;

use super::{Detect, FoundState, KeyCheck, Source};

/// A server the master can reach on its own computer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Candidate {
    pub(crate) name: &'static str,
    pub(crate) url: &'static str,
}

/// The servers looked for, in order.
pub(crate) const CANDIDATES: [Candidate; 4] = [
    Candidate {
        name: "NInfer",
        url: NINFER_LOCAL_BASE_URL,
    },
    Candidate {
        name: "Ollama",
        url: "http://127.0.0.1:11434/v1",
    },
    Candidate {
        name: "LM Studio",
        url: "http://127.0.0.1:1234/v1",
    },
    Candidate {
        name: "llama.cpp",
        url: "http://127.0.0.1:8080/v1",
    },
];

impl App {
    /// Asks the master about candidate `index`, or ends the search past the last one.
    pub(super) fn setup_probe(&mut self, index: usize) {
        let Some(master) = self.setup.master else {
            return;
        };
        let Some(candidate) = CANDIDATES.get(index) else {
            self.setup.detect = Detect::NotFound;
            return;
        };
        let asked = self.submit_id(Intent::ProbeLocalModels {
            master,
            base_url: candidate.url.to_owned(),
            secret: None,
        });
        self.setup.detect = match asked {
            Some(asked) => Detect::Probing { index, asked },
            None => Detect::NotFound,
        };
    }

    /// Checks the typed key against the found server.
    pub(super) fn setup_check_key(&mut self) {
        let (Some(master), Detect::Found { index, .. }) = (self.setup.master, &self.setup.detect)
        else {
            return;
        };
        let index = *index;
        if self.setup.key.is_blank() {
            return;
        }
        let secret = SecretBytes::new(self.setup.key.expose().trim().as_bytes().to_vec());
        let asked = self.submit_id(Intent::ProbeLocalModels {
            master,
            base_url: CANDIDATES[index].url.to_owned(),
            secret: Some(secret),
        });
        if let Some(asked) = asked {
            self.setup.detect = Detect::Found {
                index,
                state: FoundState::NeedsKey(KeyCheck::Checking(asked)),
            };
        }
    }

    /// Routes the answer of a probe; false when it is not Setup's.
    pub(crate) fn setup_probe_event(&mut self, event: &ClientEvent) -> bool {
        let ClientEvent::Intent { id, status, .. } = event else {
            return false;
        };
        match self.setup.detect.clone() {
            Detect::Probing { index, asked } if asked == *id => {
                match listed(status) {
                    Some((LocalModelListStatus::Listed, models)) if !models.is_empty() => {
                        self.setup.detect = Detect::Found {
                            index,
                            state: FoundState::Listed {
                                models,
                                chosen: 0,
                                open: false,
                            },
                        };
                    }
                    Some((LocalModelListStatus::AuthenticationFailed, _)) => {
                        self.setup.detect = Detect::Found {
                            index,
                            state: FoundState::NeedsKey(KeyCheck::Idle),
                        };
                    }
                    Some(_) | None if matches!(status, IntentStatus::Queued) => {}
                    Some(_) | None => self.setup_probe(index + 1),
                }
                true
            }
            Detect::Found {
                index,
                state: FoundState::NeedsKey(KeyCheck::Checking(asked)),
            } if asked == *id => {
                self.setup.detect = Detect::Found {
                    index,
                    state: match listed(status) {
                        Some((LocalModelListStatus::Listed, models)) if !models.is_empty() => {
                            FoundState::Listed {
                                models,
                                chosen: 0,
                                open: false,
                            }
                        }
                        Some((status, _)) => FoundState::NeedsKey(KeyCheck::Refused(status)),
                        None if matches!(status, IntentStatus::Queued) => {
                            FoundState::NeedsKey(KeyCheck::Checking(asked))
                        }
                        None => FoundState::NeedsKey(KeyCheck::Refused(
                            LocalModelListStatus::Unavailable,
                        )),
                    },
                };
                true
            }
            _ => false,
        }
    }
}

fn listed(
    status: &IntentStatus,
) -> Option<(
    LocalModelListStatus,
    Vec<client_state::view::LocalModelView>,
)> {
    match status {
        IntentStatus::Completed(IntentReply::ProbedLocalModels(view)) => {
            Some((view.status, view.models.clone()))
        }
        _ => None,
    }
}
