//! Project and session steps.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use tui_wizard::{Answer, Select, SelectItem, Step, TextInput};

use super::Shared;
use crate::commands::projects::{home_relative, local_repo_path};

pub(super) fn steps(shared: &Arc<Shared>) -> Vec<Step> {
    let local = Arc::clone(shared);
    vec![
        Step::text(
            "project_path",
            "Where is the project?",
            TextInput::new().placeholder("e.g. ~/code/my-app"),
        )
        .help("The folder of a git repository, on the computer where the hn-code server runs.")
        .review_as("Project folder")
        .validate(move |_, answer| {
            let Answer::Text(raw) = answer else {
                return Ok(());
            };
            check_path(raw.trim(), local.local.load(Ordering::Relaxed)).map(drop)
        }),
        Step::text("project_name", "Name the project", TextInput::new())
            .help("Shown in lists. Defaults to the folder's name.")
            .review_as("Project name")
            .validate(|_, answer| match answer {
                Answer::Text(name) if name.trim().is_empty() => {
                    Err("Give the project a name.".to_owned())
                }
                Answer::Text(name) if name.trim().chars().count() > 100 => {
                    Err("Use at most 100 characters.".to_owned())
                }
                _ => Ok(()),
            }),
        Step::select(
            "session_project",
            "Which project?",
            Select::new().auto_skip_single(),
        )
        .review_as("Project"),
        Step::select(
            "session_profile",
            "Which model?",
            Select::new().auto_skip_single(),
        )
        .help("The model this session starts with. You can change it later.")
        .review_as("Model"),
        Step::select(
            "mode",
            "How should hn-code work?",
            Select::new()
                .item(
                    SelectItem::new("agent", "Do the work")
                        .describe("Edits files and runs commands; asks you before anything risky."),
                )
                .item(
                    SelectItem::new("plan", "Plan first")
                        .describe("Reads your code and proposes a plan; changes nothing."),
                )
                .item(
                    SelectItem::new("ask", "Answer questions")
                        .describe("Reads your code to answer; changes nothing."),
                )
                .default_key("agent"),
        )
        .review_as("Mode"),
        Step::text(
            "title",
            "Name this session",
            TextInput::new().placeholder("e.g. Fix the login bug (optional)"),
        )
        .help("Leave empty and hn-code picks a title from your first message.")
        .review_as("Session title"),
    ]
}

/// The path to register: resolved and checked here for a local master,
/// absolute or `~/` for a remote one.
///
/// # Errors
///
/// A human message naming the problem.
pub(in crate::commands::setup) fn check_path(raw: &str, local: bool) -> Result<String, String> {
    if raw.is_empty() {
        return Err("Enter the folder of your repository.".to_owned());
    }
    if local {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
        let cwd = std::env::current_dir()
            .map_err(|_error| "The current directory is unknown; enter a full path.".to_owned())?;
        return local_repo_path(raw, home.as_deref().map(Path::new), &cwd)
            .map_err(|error| error.message().to_owned());
    }
    let absolute = Path::new(raw).is_absolute() || raw.starts_with('/');
    if absolute || home_relative(raw) {
        Ok(raw.to_owned())
    } else {
        Err("The server runs on another computer, so enter the full path there.".to_owned())
    }
}

/// The git repository the process runs in, if any: the nearest folder up from
/// the current one that holds `.git`.
pub(in crate::commands::setup) fn current_repo() -> Option<String> {
    let cwd = std::env::current_dir().ok()?;
    cwd.ancestors()
        .find(|dir| dir.join(".git").exists())
        .and_then(|dir| dir.to_str().map(str::to_owned))
}

/// A project name suggested by its folder.
pub(in crate::commands::setup) fn name_from_path(raw: &str) -> String {
    Path::new(raw.trim().trim_end_matches(['/', '\\']))
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}
