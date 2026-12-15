//! Finding a model server on this computer from the master's probe answers.
use crate::prelude::*;

use super::codes::LocalModelListStatus;
use super::models::{LocalModelView, ProbedLocalModelsView};

/// Base URLs worth probing, most likely first: ninfer, Ollama, LM Studio, llama.cpp, vLLM.
pub const LOCAL_SERVER_CANDIDATES: [&str; 5] = [
    "http://127.0.0.1:30000/v1",
    "http://127.0.0.1:11434/v1",
    "http://127.0.0.1:1234/v1",
    "http://127.0.0.1:8080/v1",
    "http://127.0.0.1:8000/v1",
];

/// What a scan of the candidate addresses found.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LocalServerFinding {
    /// A server answered with its model list, possibly empty.
    Found {
        /// Its base URL.
        base_url: String,
        /// Models it reports; context sizes only where it reports them.
        models: Vec<LocalModelView>,
    },
    /// A server answered but wants an API key before it lists models.
    NeedsKey {
        /// Its base URL.
        base_url: String,
    },
    /// Nothing usable answered.
    NoneFound,
}

impl LocalServerFinding {
    /// The server's base URL, if one was found.
    pub fn base_url(&self) -> Option<&str> {
        match self {
            Self::Found { base_url, .. } | Self::NeedsKey { base_url } => Some(base_url),
            Self::NoneFound => None,
        }
    }

    /// The context size the server reports for `model`, or `None` when it does not say.
    pub fn context_window(&self, model: &str) -> Option<u32> {
        let Self::Found { models, .. } = self else {
            return None;
        };
        models
            .iter()
            .find(|candidate| candidate.id == model)
            .and_then(|candidate| candidate.context_window_tokens)
    }

    /// The model to preselect: the only one the server lists.
    pub fn only_model(&self) -> Option<&LocalModelView> {
        match self {
            Self::Found { models, .. } => match models.as_slice() {
                [only] => Some(only),
                _ => None,
            },
            _ => None,
        }
    }
}

/// Probe answers collected for [`LOCAL_SERVER_CANDIDATES`].
#[derive(Clone, Debug, Default)]
pub struct LocalServerScan {
    answers: Vec<(String, Option<ProbedLocalModelsView>)>,
}

impl LocalServerScan {
    /// An empty scan.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the answer for `base_url`; `None` when the probe itself failed.
    pub fn record(&mut self, base_url: &str, answer: Option<ProbedLocalModelsView>) {
        self.answers.retain(|(url, _)| url != base_url);
        self.answers.push((base_url.to_owned(), answer));
    }

    /// Whether every candidate has an answer.
    pub fn complete(&self) -> bool {
        LOCAL_SERVER_CANDIDATES
            .iter()
            .all(|url| self.answers.iter().any(|(answered, _)| answered == url))
    }

    /// The best server among the answers so far: one with models, then one that needs a
    /// key, then one that answers without a model list.
    pub fn finding(&self) -> LocalServerFinding {
        let rank = |answer: &ProbedLocalModelsView| match answer.status {
            LocalModelListStatus::Listed if !answer.models.is_empty() => Some(0),
            LocalModelListStatus::AuthenticationFailed => Some(1),
            LocalModelListStatus::Listed | LocalModelListStatus::Unsupported => Some(2),
            _ => None,
        };
        let best = LOCAL_SERVER_CANDIDATES
            .iter()
            .filter_map(|url| {
                let (_, answer) = self.answers.iter().find(|(answered, _)| answered == url)?;
                let answer = answer.as_ref()?;
                Some((rank(answer)?, *url, answer))
            })
            .min_by_key(|(rank, ..)| *rank);
        match best {
            Some((_, url, answer))
                if answer.status == LocalModelListStatus::AuthenticationFailed =>
            {
                LocalServerFinding::NeedsKey {
                    base_url: url.to_owned(),
                }
            }
            Some((_, url, answer)) => LocalServerFinding::Found {
                base_url: url.to_owned(),
                models: answer.models.clone(),
            },
            None => LocalServerFinding::NoneFound,
        }
    }
}
