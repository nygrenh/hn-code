//! The open script rows and the reads they need.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use client_present::ScriptPages;
use client_state::view::{Intent, IntentId, IntentReply};

use crate::app::App;
use crate::approvals::CallKey;
use crate::conversation::keys::{RowId, RowKey};

use super::source::{ScriptSource, Source};

/// Rows drawn at once.
pub(crate) const PAGE_ROWS: usize = 20;

/// Script row events.
#[derive(Clone, Debug)]
pub(crate) enum ScriptMsg {
    /// Time passed while a script runs.
    Tick,
    Newer(CallKey),
    Older(CallKey),
    /// Reads the page again after a failure.
    Retry(CallKey),
    /// The complete source, read and split; `None` when that failed.
    SourceReady(CallKey, Option<Arc<ScriptSource>>),
    /// Reads the complete source again.
    ReadSource(CallKey),
}

/// The open scripts' pages, and whether the shown session runs one.
#[derive(Debug, Default)]
pub(crate) struct ScriptsUi {
    open: HashMap<CallKey, ScriptPages>,
    pub(super) sources: HashMap<CallKey, Source>,
    pub(crate) running: bool,
}

impl ScriptsUi {
    pub(crate) fn history(&self, script: CallKey) -> Option<&ScriptPages> {
        self.open.get(&script)
    }

    pub(super) fn open(&self) -> impl Iterator<Item = &CallKey> {
        self.open.keys()
    }

    /// The source reads in flight.
    pub(crate) fn reading(&self) -> impl Iterator<Item = IntentId> {
        self.sources.values().filter_map(|source| match source {
            Source::Reading { intent, .. } => Some(*intent),
            Source::Parsing | Source::Ready(_) | Source::Failed => None,
        })
    }

    pub(crate) fn source(&self, script: CallKey) -> Option<&Source> {
        self.sources.get(&script)
    }
}

impl App {
    pub(crate) fn script_update(&mut self, message: ScriptMsg) {
        match message {
            ScriptMsg::Tick => {}
            ScriptMsg::Newer(key) => {
                if let Some(history) = self.scripts.open.get_mut(&key) {
                    history.back();
                }
            }
            ScriptMsg::Older(key) => {
                let Some(history) = self.scripts.open.get_mut(&key) else {
                    return;
                };
                let page = self.model.remote(&history.request()).value;
                if let Some(IntentReply::Children(page)) = page.as_deref() {
                    history.forward(page);
                }
            }
            ScriptMsg::Retry(key) => {
                if let Some(history) = self.scripts.open.get_mut(&key) {
                    history.retry();
                }
            }
            ScriptMsg::SourceReady(key, source) => self.source_ready(key, source),
            ScriptMsg::ReadSource(key) => {
                self.scripts.sources.remove(&key);
            }
        }
        self.scripts_sync(Instant::now());
    }

    /// Starts or drops the history of a row the user opened or closed.
    pub(crate) fn script_toggled(&mut self, key: RowKey) {
        let RowId::Tool(id) = key.row else { return };
        let script = (key.session, id);
        if !self.toggled.contains(&key) {
            self.scripts.open.remove(&script);
            return;
        }
        let is_script = self
            .model
            .transcript(key.session)
            .and_then(|view| view.tool_call(id))
            .is_some_and(|(_, call)| {
                client_present::tool_kind(&call.tool) == client_present::ToolKind::Script
            });
        if is_script {
            let pages = ScriptPages::new(script.0, script.1, PAGE_ROWS);
            self.scripts.open.insert(script, pages);
            self.scripts_sync(Instant::now());
        }
    }

    /// Notes whether a script runs and reads the open pages that fell behind.
    pub(crate) fn scripts_sync(&mut self, now: Instant) {
        let shown = self.active.and_then(|id| self.model.transcript(id));
        self.scripts.running = shown.is_some_and(client_present::runs_script);
        let (Some(session), Some(sink)) = (self.active, self.sink.clone()) else {
            return;
        };
        let model = std::sync::Arc::clone(&self.model);
        let Some(view) = model.transcript(session) else {
            return;
        };
        for (key, history) in &mut self.scripts.open {
            let Some((_, call)) = (key.0 == session).then(|| view.tool_call(key.1)).flatten()
            else {
                continue;
            };
            let held = model.remote(&history.request());
            let Some(request) = history.due(call, &held, now) else {
                continue;
            };
            if let Err(error) = sink.submit(Intent::Read(request)) {
                tracing::warn!(%error, "script calls not read");
            }
        }
        self.source_sync();
    }
}
