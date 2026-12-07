//! Process-tree containment for Windows with job objects.
//!
//! [`spawn`] creates a [`Job`] with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, starts
//! the command with `CREATE_SUSPENDED`, assigns it to the job and only then resumes
//! its threads. No code of the child runs outside the job, and every descendant it
//! starts joins the job. Windows 8 and later nest jobs, so this also works when hn-code
//! itself runs inside a job. Dropping the [`Job`] closes its only handle and kills
//! every process still in it.
//!
//! Unix callers use process groups instead; there the crate holds only its errors.
#![cfg_attr(not(windows), forbid(unsafe_code))]
#![cfg_attr(
    not(windows),
    expect(unused_macros, reason = "errors are constructed only on windows")
)]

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
        Internal
    }
);

#[cfg(windows)]
pub use job::{Job, spawn};

#[cfg(windows)]
mod job;

pub mod prelude;
pub mod re_exports;
