//! Independent closure of process trees whose owners went away.
use crate::prelude::*;

use std::{fmt, sync::Arc, time::Duration};

use tokio::{
    process::Command,
    sync::mpsc,
    task::JoinSet,
    time::{Instant, sleep},
};

use crate::ProcessTree;

/// How often an unfinished closure is retried.
const POLL: Duration = Duration::from_millis(10);
/// How long one attempt to reap a killed tree lasts.
const ATTEMPT: Duration = Duration::from_secs(5);

/// Called once a tree is confirmed gone. `false` asks to be called again.
pub type ClosedNotice = Arc<dyn Fn() -> bool + Send + Sync>;

/// Accepts trees abandoned by their owners. Clones share one [`ReaperWorker`].
#[derive(Clone)]
pub struct TreeReaper(mpsc::UnboundedSender<Abandoned>);

impl TreeReaper {
    /// Creates a reaper and the worker that its owner must run.
    pub fn new() -> (Self, ReaperWorker) {
        // Bounded by the process slots: each entry is one started or starting process.
        let (sender, receiver) = mpsc::unbounded_channel();
        (Self(sender), ReaperWorker(receiver))
    }
}

impl fmt::Debug for TreeReaper {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TreeReaper")
            .field("running", &!self.0.is_closed())
            .finish()
    }
}

/// Kills and reaps abandoned trees, then gives their notices.
pub struct ReaperWorker(mpsc::UnboundedReceiver<Abandoned>);

impl ReaperWorker {
    /// Serves until `stop` resolves or every [`TreeReaper`] is dropped, then drains.
    ///
    /// Notices are given only after the leader is reaped and the tree is empty.
    /// The drain has no deadline of its own: the caller bounds it by dropping the
    /// future, which kills the remaining trees without giving their notices.
    ///
    /// # Panics
    /// Panics if polled outside a Tokio runtime with I/O and time enabled.
    pub async fn run(mut self, stop: impl Future<Output = ()> + Send) {
        let mut closing = JoinSet::new();
        tokio::pin!(stop);
        let mut stopped = false;
        loop {
            tokio::select! {
                abandoned = self.0.recv() => match abandoned {
                    Some(abandoned) => {
                        closing.spawn(abandoned.close());
                    }
                    None => break,
                },
                () = &mut stop, if !stopped => {
                    stopped = true;
                    self.0.close();
                }
                Some(_) = closing.join_next() => {}
            }
        }
        while closing.join_next().await.is_some() {}
    }
}

impl fmt::Debug for ReaperWorker {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReaperWorker")
            .field("waiting", &self.0.len())
            .finish()
    }
}

struct Abandoned {
    tree: Option<ProcessTree>,
    held: Vec<Box<dyn Send>>,
    notice: Option<ClosedNotice>,
}

impl Abandoned {
    async fn close(mut self) {
        if let Some(tree) = &mut self.tree {
            while !tree.disarm_if_empty() {
                let now = Instant::now();
                // A failure keeps the tree, so the next attempt can succeed.
                if tree.stop(now, now + ATTEMPT).await.is_err() || tree.alive() {
                    sleep(POLL).await;
                }
            }
        }
        self.tree = None;
        self.held.clear();
        if let Some(notice) = self.notice.take() {
            while !notice() {
                sleep(POLL).await;
            }
        }
    }
}

/// Owns one process tree for an operation that may be cancelled at any time.
///
/// Dropping the watch without [`Self::finish`] hands the tree, what it holds and
/// its notice to the reaper. Create it before starting the operation, so an
/// operation dropped before its process started is confirmed as well. Without a
/// reaper a dropped watch kills the tree and confirms nothing.
pub struct TreeWatch {
    reaper: Option<TreeReaper>,
    abandoned: Option<Abandoned>,
}

impl TreeWatch {
    /// Creates a watch without a process.
    pub fn new(reaper: Option<TreeReaper>, notice: Option<ClosedNotice>) -> Self {
        Self {
            reaper,
            abandoned: Some(Abandoned {
                tree: None,
                held: Vec::new(),
                notice,
            }),
        }
    }

    /// Keeps `resource`, such as a slot permit, until the tree is gone.
    pub fn hold(&mut self, resource: impl Send + 'static) {
        if let Some(abandoned) = &mut self.abandoned {
            abandoned.held.push(Box::new(resource));
        }
    }

    /// Starts `command` as this watch's tree.
    /// # Errors
    /// [`ErrorKind::Internal`] if a tree was already started, and any error of
    /// [`ProcessTree::spawn`]; nothing runs then.
    /// # Panics
    /// Never.
    pub fn spawn(&mut self, command: &mut Command) -> Result<&mut ProcessTree, Error> {
        let slot = self
            .abandoned
            .as_mut()
            .map(|abandoned| &mut abandoned.tree)
            .filter(|tree| tree.is_none())
            .ok_or_else(|| process_tree_err!(Internal, "a process tree was already started"))?;
        Ok(slot.insert(ProcessTree::spawn(command)?))
    }

    /// Returns the tree, if one was started.
    pub fn tree(&mut self) -> Option<&mut ProcessTree> {
        self.abandoned.as_mut()?.tree.as_mut()
    }

    /// Ends the watch without a notice if nothing of the tree is left.
    ///
    /// Otherwise the reaper takes over as if the watch had been dropped.
    /// Returns whether the tree is gone.
    pub fn finish(mut self) -> bool {
        let gone = self.tree().is_none_or(ProcessTree::disarm_if_empty);
        if gone {
            self.abandoned = None;
        }
        gone
    }
}

impl Drop for TreeWatch {
    fn drop(&mut self) {
        if let (Some(reaper), Some(abandoned)) = (&self.reaper, self.abandoned.take()) {
            // A stopped reaper returns the tree, whose own drop kills it unconfirmed.
            drop(reaper.0.send(abandoned));
        }
    }
}

impl fmt::Debug for TreeWatch {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TreeWatch")
            .field(
                "tree",
                &self.abandoned.as_ref().and_then(|a| a.tree.as_ref()),
            )
            .field("reaper", &self.reaper)
            .finish_non_exhaustive()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    const fn assert_send<T: Send>() {}
    assert_send_sync::<TreeReaper>();
    assert_send::<ReaperWorker>();
    assert_send::<TreeWatch>();
};
