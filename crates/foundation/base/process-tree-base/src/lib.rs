//! Process-tree containment with Unix process groups and Windows job objects.
//!
//! [`spawn`] creates a [`Job`] with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, starts
//! the command with `CREATE_SUSPENDED`, assigns it to the job and only then resumes
//! its threads. No code of the child runs outside the job, and every descendant it
//! starts joins the job. Windows 8 and later nest jobs, so this also works when hn-code
//! itself runs inside a job. Dropping the [`Job`] closes its only handle and kills
//! every process still in it.
//!
//! [`ProcessTree`] provides the common spawn, stop and reap interface. [`TreeWatch`]
//! hands a tree whose owner was dropped to a [`TreeReaper`], which confirms its end.
#![cfg_attr(not(windows), forbid(unsafe_code))]

error_base::define_error!(
    Error,
    ErrorKind,
    process_tree_err {
        Create,
        Spawn,
        Assign,
        Resume,
        Terminate,
        Query,
        Cleanup,
        Internal
    }
);

#[cfg(windows)]
pub use job::{Job, spawn};

#[cfg(windows)]
mod job;

pub use group::{ProcessTree, StopKind};

mod group;

pub use reaper::{ClosedNotice, ReaperWorker, TreeReaper, TreeWatch};

mod reaper;

pub mod prelude;
pub mod re_exports;

#[cfg(all(test, unix))]
mod tests;
