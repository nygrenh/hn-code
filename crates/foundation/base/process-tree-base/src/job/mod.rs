//! Job object FFI; the crate's only unsafe code.
#![expect(unsafe_code, reason = "job objects have no safe std or tokio API")]
use crate::prelude::*;

use std::{
    ffi::c_void,
    fmt,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
};

use tokio::process::{Child, Command};
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        },
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
            QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
        },
        Threading::{CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME},
    },
};

/// Exit code of processes the job terminates.
const KILLED_EXIT_CODE: u32 = 1;

/// A job object whose processes die when it is terminated or dropped.
pub struct Job {
    handle: OwnedHandle,
}

impl Job {
    /// Creates an empty job with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    ///
    /// The handle is not inheritable, so children never keep the job open.
    ///
    /// # Errors
    /// [`ErrorKind::Create`] when the job cannot be created or configured; nothing
    /// is left behind.
    ///
    /// # Panics
    /// Never.
    pub fn new() -> Result<Self, Error> {
        // SAFETY: null attributes and name create an unnamed, non-inheritable job.
        let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if raw.is_null() {
            return Err(process_tree_err!(
                Create,
                "failed to create job object",
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: `raw` is a new handle nothing else owns.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = size_of_u32::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()?;
        // SAFETY: `limits` is live and `size` matches this information class.
        let set = unsafe {
            SetInformationJobObject(
                handle.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                ptr::from_ref(&limits).cast::<c_void>(),
                size,
            )
        };
        if set == 0 {
            return Err(process_tree_err!(
                Create,
                "failed to set job kill-on-close limit",
                std::io::Error::last_os_error()
            ));
        }
        Ok(Self { handle })
    }

    /// Returns how many processes in the job are still running.
    ///
    /// # Errors
    /// [`ErrorKind::Query`] when the job cannot be queried.
    ///
    /// # Panics
    /// Never.
    pub fn active_processes(&self) -> Result<u32, Error> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let size = size_of_u32::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>()?;
        // SAFETY: `info` is live and writable and `size` matches this information class.
        let queried = unsafe {
            QueryInformationJobObject(
                self.handle.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                ptr::from_mut(&mut info).cast::<c_void>(),
                size,
                ptr::null_mut(),
            )
        };
        if queried == 0 {
            return Err(process_tree_err!(
                Query,
                "failed to query job processes",
                std::io::Error::last_os_error()
            ));
        }
        Ok(info.ActiveProcesses)
    }

    /// Starts terminating every process in the job; returns before they are gone.
    ///
    /// # Errors
    /// [`ErrorKind::Terminate`] when the job cannot be terminated; dropping it still
    /// kills its processes.
    ///
    /// # Panics
    /// Never.
    pub fn terminate(&self) -> Result<(), Error> {
        // SAFETY: the handle is a live job handle owned by `self`.
        let terminated =
            unsafe { TerminateJobObject(self.handle.as_raw_handle(), KILLED_EXIT_CODE) };
        if terminated == 0 {
            return Err(process_tree_err!(
                Terminate,
                "failed to terminate job",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    fn assign(&self, child: &Child) -> Result<(), Error> {
        let process = child
            .raw_handle()
            .ok_or_else(|| process_tree_err!(Internal, "spawned process has no handle"))?;
        // SAFETY: `process` stays valid while `child` is borrowed and unreaped.
        let assigned = unsafe { AssignProcessToJobObject(self.handle.as_raw_handle(), process) };
        if assigned == 0 {
            return Err(process_tree_err!(
                Assign,
                "failed to assign process to job",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }
}

impl fmt::Debug for Job {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Job").finish_non_exhaustive()
    }
}

/// Spawns `command` suspended, adds it to a new [`Job`] and resumes it.
///
/// Replaces the command's creation flags with `CREATE_SUSPENDED`. The process
/// handle stays open until the returned child is reaped, so its id cannot be reused
/// while its threads are resumed.
///
/// # Errors
/// [`ErrorKind::Create`] when no job can be made and [`ErrorKind::Spawn`] when the
/// command does not start; nothing runs then. [`ErrorKind::Assign`],
/// [`ErrorKind::Resume`] or [`ErrorKind::Internal`] when containment fails; the child
/// is killed before it runs, or with the job when it was already resumed.
///
/// # Panics
/// Never.
pub fn spawn(command: &mut Command) -> Result<(Child, Job), Error> {
    let job = Job::new()?;
    command.creation_flags(CREATE_SUSPENDED);
    let mut child = command
        .spawn()
        .map_err(|error| process_tree_err!(Spawn, "failed to start process", error))?;
    let contained = job.assign(&child).and_then(|()| {
        let id = child
            .id()
            .ok_or_else(|| process_tree_err!(Internal, "spawned process has no id"))?;
        resume_threads(id)
    });
    if let Err(error) = contained {
        // The job's drop kills a resumed child; this kills one that never joined it.
        child.start_kill().unwrap_or_default();
        return Err(error);
    }
    Ok((child, job))
}

/// Resumes every thread of the suspended process `id`.
fn resume_threads(id: u32) -> Result<(), Error> {
    // SAFETY: a thread snapshot takes no pointers; the result is checked below.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(process_tree_err!(
            Resume,
            "failed to snapshot threads",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: `raw` is a new snapshot handle nothing else owns.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = THREADENTRY32 {
        dwSize: size_of_u32::<THREADENTRY32>()?,
        ..THREADENTRY32::default()
    };
    // SAFETY: `entry` is live, writable and has `dwSize` set.
    let mut more = unsafe { Thread32First(snapshot.as_raw_handle(), &raw mut entry) } != 0;
    let mut resumed = 0_usize;
    while more {
        if entry.th32OwnerProcessID == id {
            resume_thread(entry.th32ThreadID)?;
            resumed = resumed.saturating_add(1);
        }
        // SAFETY: as for `Thread32First`.
        more = unsafe { Thread32Next(snapshot.as_raw_handle(), &raw mut entry) } != 0;
    }
    if resumed == 0 {
        return Err(process_tree_err!(
            Resume,
            "suspended process has no threads"
        ));
    }
    Ok(())
}

fn resume_thread(thread: u32) -> Result<(), Error> {
    // SAFETY: opening a thread by id takes no pointers; the result is checked below.
    let raw = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, thread) };
    if raw.is_null() {
        return Err(process_tree_err!(
            Resume,
            "failed to open suspended thread",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: `raw` is a new thread handle nothing else owns.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    // SAFETY: `handle` is live and has THREAD_SUSPEND_RESUME access.
    let previous = unsafe { ResumeThread(handle.as_raw_handle()) };
    if previous == u32::MAX {
        return Err(process_tree_err!(
            Resume,
            "failed to resume thread",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

fn size_of_u32<T>() -> Result<u32, Error> {
    u32::try_from(size_of::<T>())
        .map_err(|error| process_tree_err!(Internal, "win32 structure is too large", error))
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Job>();
};
