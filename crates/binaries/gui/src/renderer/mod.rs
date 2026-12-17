//! Picks the GPU backend. iced reads it only from the environment, so each try is an exec of this
//! binary.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::{ffi::OsString, path::Path, process::Command};

/// `<pid>:<index into LADDER>`; the pid tells our own exec from an inherited value.
const STEP: &str = "HN_CODE_GUI_RENDERER";
const ICED_BACKEND: &str = "ICED_BACKEND";
const WGPU_BACKEND: &str = "WGPU_BACKEND";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Backend {
    Vulkan,
    Gl,
    Software,
}

/// GL is never enabled beside Vulkan, where it breaks device creation on NVIDIA Wayland.
/// Vulkan is retried because that driver also refuses new devices now and then.
const LADDER: [Backend; 5] = [
    Backend::Vulkan,
    Backend::Vulkan,
    Backend::Vulkan,
    Backend::Gl,
    Backend::Software,
];

/// What this process has to do about the backend.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Plan {
    /// The user's environment chooses, or the platform has one native backend.
    Environment,
    /// Exec the first try.
    Start,
    /// Run with the backend of this try.
    Step(usize),
}

impl Plan {
    pub(crate) fn read() -> Self {
        let step = std::env::var(STEP).ok();
        let chosen = [ICED_BACKEND, WGPU_BACKEND]
            .iter()
            .any(|name| std::env::var_os(name).is_some());
        if cfg!(target_os = "linux") {
            Self::of(step.as_deref(), chosen, std::process::id())
        } else {
            Self::Environment
        }
    }

    fn of(step: Option<&str>, chosen: bool, pid: u32) -> Self {
        let Some((owner, index)) = step.and_then(|step| step.split_once(':')) else {
            return if chosen {
                Self::Environment
            } else {
                Self::Start
            };
        };
        match index.parse() {
            Ok(index) if owner.parse() == Ok(pid) && index < LADDER.len() => Self::Step(index),
            _ => Self::Start,
        }
    }

    pub(crate) fn backend(self) -> Option<Backend> {
        match self {
            Self::Step(index) => LADDER.get(index).copied(),
            Self::Environment | Self::Start => None,
        }
    }

    /// The try after this one.
    pub(crate) fn next(self) -> Option<usize> {
        match self {
            Self::Start => Some(0),
            Self::Step(index) => Some(index + 1).filter(|next| *next < LADDER.len()),
            Self::Environment => None,
        }
    }
}

/// Replaces this process with try `index`, keeping its arguments. Returns only on failure.
#[cfg(unix)]
pub(crate) fn exec(index: usize) -> std::io::Error {
    use std::os::unix::process::CommandExt;

    let mut args = std::env::args_os();
    let mut command = Command::new("/proc/self/exe");
    if let Some(name) = args.next() {
        command.arg0(name);
    }
    // A retry must not clear local state a second time.
    command.args(args.filter(|arg: &OsString| index == 0 || arg != "--clear"));
    command.env(STEP, format!("{}:{index}", std::process::id()));
    match LADDER.get(index) {
        Some(Backend::Vulkan) => command
            .env(ICED_BACKEND, "wgpu")
            .env(WGPU_BACKEND, "vulkan"),
        Some(Backend::Gl) => command.env(ICED_BACKEND, "wgpu").env(WGPU_BACKEND, "gl"),
        Some(Backend::Software) | None => command.env(ICED_BACKEND, "tiny-skia"),
    };
    command.exec()
}

/// An exec of `/proc/self/exe` names the process "exe"; restores the name it was started as.
pub(crate) fn keep_name() {
    let started_as = std::env::args_os().next();
    if let Some(name) = started_as
        .as_deref()
        .and_then(|arg| Path::new(arg).file_name())
        && let Err(error) = std::fs::write("/proc/self/comm", name.as_encoded_bytes())
    {
        tracing::warn!(%error, "process name not restored");
    }
}

#[cfg(not(unix))]
pub(crate) fn exec(_index: usize) -> std::io::Error {
    std::io::ErrorKind::Unsupported.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_choice_wins_and_an_inherited_step_does_not() {
        assert_eq!(Plan::of(None, true, 7), Plan::Environment);
        assert_eq!(Plan::of(None, false, 7), Plan::Start);
        assert_eq!(Plan::of(Some("7:2"), true, 7), Plan::Step(2));
        assert_eq!(Plan::of(Some("8:2"), true, 7), Plan::Start);
        assert_eq!(Plan::of(Some("7:99"), true, 7), Plan::Start);
    }

    #[test]
    fn the_ladder_ends_in_software() {
        let mut plan = Plan::Start;
        let mut tried = Vec::new();
        while let Some(index) = plan.next() {
            plan = Plan::Step(index);
            tried.extend(plan.backend());
        }
        assert_eq!(tried, LADDER);
        assert_eq!(tried.last(), Some(&Backend::Software));
    }
}
