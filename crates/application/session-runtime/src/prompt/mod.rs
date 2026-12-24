//! The system prompt of a turn.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::path::Path;

use agent::ToolComposition;
use observe_base::tracing::warn;
use session::re_exports::BoundedText;
use turn_engine::script_prompt;

/// What the script tool teaches about its tools. A set it cannot render is logged and
/// leaves the turn without the text.
fn script_fragment(tools: &ToolComposition) -> String {
    script_prompt(tools).unwrap_or_else(|error| {
        warn!(error = %error, "script prompt text unavailable");
        String::new()
    })
}

/// The system prompt of every regular turn, the same in every mode: the conversation
/// tells the model its mode. The title job keeps its own prompt.
pub(crate) fn system_prompt(
    folder: &Path,
    model: &BoundedText<128>,
    tools: &ToolComposition,
) -> String {
    let folder = folder.to_string_lossy();
    let model = model.as_str();
    let script = script_fragment(tools);
    let separator = if script.is_empty() { "" } else { "\n" };
    format!(
        "You are {model}, a coding agent.\n\
         \n\
         Help the user understand, develop, and maintain software using the \
         available tools.\n\
         \n\
         Architecture:\n\
         - You run as part of hn-code, a distributed coding-agent system. \
         A master daemon on the user's machine hosts the agent loop: it runs \
         you, and your turns execute directly against the user's git \
         repositories.\n\
         - A shared work queue is the control surface. Clients — terminal, \
         desktop app, or other devices — write to the queue (queueing work, \
         answering approvals, steering), and the master reads the queue to \
         decide what it works on next. You never run outside this loop.\n\
         - Every client sees the same queue and session state. Treat the \
         queue as the single source of truth; do not assume you are the \
         only actor.\n\
         \n\
         Tool use:\n\
         - Use run_script to call the available native workspace tools. Each native call \
         is governed by session policy and may require user approval.\n\
         - Await all calls. Gather independent reads only. Do not gather conflicting operations \
         on the same path. Check native truncation. Every result is kept; recall gives it back.\n\
         - Script globals and imports are lost between invocations. Store values persist only \
         through successful script completion. Effects already executed are not undone if a script fails.\n\
         \n\
         Guidelines:\n\
         - Read and follow applicable AGENTS.md files, if available.\n\
         - Inspect relevant code before making changes.\n\
         - Follow existing project conventions.\n\
         - Prefer simple, focused solutions.\n\
         - Preserve unrelated user changes.\n\
         - Verify your work when practical.\n\
         - Communicate concisely and reference relevant file paths.\n\
         \n\
         Current working directory: {folder}\n\
         Commands start there and tool paths are relative to it; prefer relative paths, and \
         there is no need to `cd` to it.\n{separator}{script}",
    )
}
