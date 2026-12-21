use crate::prelude::*;

use std::{
    sync::mpsc::{self, RecvTimeoutError, Sender},
    thread::JoinHandle,
    time::Duration,
};

pub(crate) struct ParentWatch {
    stop: Sender<()>,
    join: JoinHandle<()>,
}

impl ParentWatch {
    pub(crate) fn start() -> Result<Self, Error> {
        let parent = std::os::unix::process::parent_id();
        let (stop, receiver) = mpsc::channel();
        let join = std::thread::Builder::new()
            .name("parent-watch".into())
            .spawn(move || {
                while let Err(RecvTimeoutError::Timeout) =
                    receiver.recv_timeout(Duration::from_millis(50))
                {
                    if std::os::unix::process::parent_id() != parent {
                        std::process::exit(79);
                    }
                }
            })
            .map_err(|error| host_err!(Io, "cannot start parent watchdog", error))?;
        Ok(Self { stop, join })
    }

    pub(crate) fn finish(self) -> Result<(), Error> {
        let signal = self.stop.send(());
        let joined = self.join.join();
        if signal.is_err() || joined.is_err() {
            return Err(host_err!(Io, "parent watchdog failed"));
        }
        Ok(())
    }
}
