//! Finding a model server beside the master and reading its models.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{
    ClientEvent, Intent, IntentReply, IntentStatus, LOCAL_SERVER_CANDIDATES, LocalModelListStatus,
    LocalServerFinding, LocalServerScan, ProbedLocalModelsView, SecretBytes,
};

use crate::app::App;

use super::{Detect, FoundState, KeyCheck};

/// What a server calls itself, by the port it usually listens on.
pub(crate) fn server_name(url: &str) -> &'static str {
    match url
        .rsplit(':')
        .next()
        .and_then(|rest| rest.split('/').next())
    {
        Some("30000") => "NInfer",
        Some("11434") => "Ollama",
        Some("1234") => "LM Studio",
        Some("8080") => "llama.cpp",
        Some("8000") => "vLLM",
        _ => "Local server",
    }
}

/// The finding a found server stands for, for wording.
pub(crate) fn finding_of(url: &str, state: &FoundState) -> LocalServerFinding {
    match state {
        FoundState::NeedsKey(_) => LocalServerFinding::NeedsKey {
            base_url: url.to_owned(),
        },
        FoundState::Listed { models, .. } => LocalServerFinding::Found {
            base_url: url.to_owned(),
            models: models.clone(),
        },
    }
}

impl App {
    /// Asks the master about every candidate address.
    pub(super) fn setup_probe(&mut self) {
        let Some(master) = self.setup.master else {
            return;
        };
        let mut asked = Vec::new();
        for url in LOCAL_SERVER_CANDIDATES {
            let sent = self.submit_id(Intent::ProbeLocalModels {
                master,
                base_url: url.to_owned(),
                secret: None,
            });
            asked.extend(sent.map(|id| (url, id)));
        }
        self.setup.detect = if asked.is_empty() {
            Detect::NotFound
        } else {
            Detect::Scanning {
                asked,
                scan: LocalServerScan::new(),
            }
        };
    }

    /// Checks the typed key against the found server.
    pub(super) fn setup_check_key(&mut self) {
        let (Some(master), Detect::Found { url, .. }) = (self.setup.master, &self.setup.detect)
        else {
            return;
        };
        let url = url.clone();
        if self.setup.key.is_blank() {
            return;
        }
        let secret = SecretBytes::new(self.setup.key.expose().trim().as_bytes().to_vec());
        let asked = self.submit_id(Intent::ProbeLocalModels {
            master,
            base_url: url.clone(),
            secret: Some(secret),
        });
        if let Some(asked) = asked {
            self.setup.detect = Detect::Found {
                url,
                state: FoundState::NeedsKey(KeyCheck::Checking(asked)),
            };
        }
    }

    /// Routes the answer of a probe; false when it is not Setup's.
    pub(crate) fn setup_probe_event(&mut self, event: &ClientEvent) -> bool {
        let ClientEvent::Intent { id, status, .. } = event else {
            return false;
        };
        match &mut self.setup.detect {
            Detect::Scanning { asked, scan } => {
                let Some((url, _)) = asked.iter().find(|(_, asked)| asked == id).copied() else {
                    return false;
                };
                match status {
                    IntentStatus::Queued | IntentStatus::Uncertain => return true,
                    other => scan.record(url, probed(other)),
                }
                if scan.complete() {
                    let finding = scan.finding();
                    self.setup.detect = found(finding);
                }
                true
            }
            Detect::Found {
                url,
                state: FoundState::NeedsKey(KeyCheck::Checking(asked)),
            } if asked == id => {
                let url = url.clone();
                let state = match status {
                    IntentStatus::Queued | IntentStatus::Uncertain => return true,
                    other => match probed(other) {
                        Some(view)
                            if view.status == LocalModelListStatus::Listed
                                && !view.models.is_empty() =>
                        {
                            listed(view.models)
                        }
                        Some(view) => FoundState::NeedsKey(KeyCheck::Refused(view.status)),
                        None => FoundState::NeedsKey(KeyCheck::Refused(
                            LocalModelListStatus::Unavailable,
                        )),
                    },
                };
                self.setup.detect = Detect::Found { url, state };
                true
            }
            _ => false,
        }
    }
}

fn found(finding: LocalServerFinding) -> Detect {
    match finding {
        LocalServerFinding::Found { base_url, models } if !models.is_empty() => Detect::Found {
            url: base_url,
            state: listed(models),
        },
        LocalServerFinding::NeedsKey { base_url } => Detect::Found {
            url: base_url,
            state: FoundState::NeedsKey(KeyCheck::Idle),
        },
        LocalServerFinding::Found { .. } | LocalServerFinding::NoneFound => Detect::NotFound,
    }
}

fn listed(models: Vec<client_state::view::LocalModelView>) -> FoundState {
    FoundState::Listed {
        models,
        chosen: 0,
        open: false,
    }
}

fn probed(status: &IntentStatus) -> Option<ProbedLocalModelsView> {
    match status {
        IntentStatus::Completed(IntentReply::ProbedLocalModels(view)) => Some((**view).clone()),
        _ => None,
    }
}
