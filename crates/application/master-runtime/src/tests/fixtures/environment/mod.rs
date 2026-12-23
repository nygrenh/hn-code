//! An environment store that builds nothing. What it keeps outlives a runtime, as files do.
use crate::prelude::*;

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, AtomicUsize, Ordering},
    },
};

use base::BoxFuture;
use exec::{
    Environment, EnvironmentControl, EnvironmentFreshness, EnvironmentProblem, EnvironmentSpec,
    EnvironmentStore, KeptEnvironment, SourceReport,
};
use integrity_base::{EnvironmentIdentity, SourceIdentity};
use tokio::sync::Semaphore;

#[derive(Debug)]
pub(crate) struct Kept(u8);

impl KeptEnvironment for Kept {
    fn identity(&self) -> EnvironmentIdentity {
        environment_id(self.0)
    }
    fn source(&self) -> SourceIdentity {
        source_id(self.0)
    }
    fn commit(&self) -> &str {
        "0123abcd"
    }
    fn system(&self) -> &str {
        "x86_64-linux"
    }
    fn variables(&self) -> Vec<String> {
        vec!["MARK".to_owned(), "PATH".to_owned()]
    }
    fn environment(&self) -> Result<Environment, exec::Error> {
        Environment::standard().set("MARK", self.0.to_string())
    }
}

pub(crate) fn environment_id(byte: u8) -> EnvironmentIdentity {
    EnvironmentIdentity::from_bytes([byte; 32])
}

pub(crate) fn source_id(byte: u8) -> SourceIdentity {
    SourceIdentity::from_bytes([byte + 100; 32])
}

/// A folder whose contents are one number: the source and the environment follow it.
#[derive(Debug)]
pub(crate) struct FakeStore {
    pub(crate) contents: AtomicU8,
    kept: Mutex<HashMap<EnvironmentIdentity, Arc<Kept>>>,
    /// Each capture takes a permit before it ends.
    pub(crate) gate: Semaphore,
    pub(crate) captures: AtomicUsize,
    pub(crate) probes: AtomicUsize,
    /// Ends every capture and check with this.
    pub(crate) failure: Mutex<Option<(EnvironmentProblem, &'static str)>>,
    /// The folder of each request.
    pub(crate) specs: Mutex<Vec<EnvironmentSpec>>,
}

impl Default for FakeStore {
    fn default() -> Self {
        Self {
            contents: AtomicU8::new(1),
            kept: Mutex::default(),
            gate: Semaphore::new(Semaphore::MAX_PERMITS),
            captures: AtomicUsize::new(0),
            probes: AtomicUsize::new(0),
            failure: Mutex::default(),
            specs: Mutex::default(),
        }
    }
}

impl FakeStore {
    pub(crate) fn set_contents(&self, byte: u8) {
        self.contents.store(byte, Ordering::SeqCst);
    }

    /// Loses everything it kept, as another machine would have.
    pub(crate) fn lose(&self) {
        self.kept.lock().expect("lock").clear();
    }

    fn now(&self) -> u8 {
        self.contents.load(Ordering::SeqCst)
    }

    fn fail(&self) -> Result<(), exec::Error> {
        match *self
            .failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            Some((problem, text)) => Err(error(problem, text)),
            None => Ok(()),
        }
    }
}

fn error(problem: EnvironmentProblem, text: &str) -> exec::Error {
    exec::Error::new(exec::ErrorKind::Environment { problem }, text)
}

impl EnvironmentStore for FakeStore {
    fn inspect<'a>(
        &'a self,
        spec: &'a EnvironmentSpec,
        _control: EnvironmentControl,
    ) -> BoxFuture<'a, Result<SourceReport, exec::Error>> {
        Box::pin(async move {
            self.specs.lock().expect("lock").push(spec.clone());
            self.fail()?;
            Ok(SourceReport {
                identity: source_id(self.now()),
                commit: "0123abcd".to_owned(),
                inputs: spec.inputs.clone(),
                files: vec!["flake.nix".to_owned()],
                variables: vec!["PATH".to_owned()],
            })
        })
    }

    fn capture<'a>(
        &'a self,
        _spec: &'a EnvironmentSpec,
        source: SourceIdentity,
        control: EnvironmentControl,
    ) -> BoxFuture<'a, Result<Arc<dyn KeptEnvironment>, exec::Error>> {
        Box::pin(async move {
            self.captures.fetch_add(1, Ordering::SeqCst);
            let byte = self.now();
            if source_id(byte) != source {
                return Err(error(EnvironmentProblem::SourceChanged, "source changed"));
            }
            tokio::select! {
                biased;
                () = control.cancellation.cancelled() => {
                    return Err(error(EnvironmentProblem::Cancelled, "capture cancelled"));
                }
                permit = self.gate.acquire() => permit.expect("open").forget(),
            }
            self.fail()?;
            let kept = Arc::new(Kept(byte));
            self.kept
                .lock()
                .expect("lock")
                .insert(kept.identity(), Arc::clone(&kept));
            Ok(kept as Arc<dyn KeptEnvironment>)
        })
    }

    fn probe<'a>(
        &'a self,
        _spec: &'a EnvironmentSpec,
        source: SourceIdentity,
        _control: EnvironmentControl,
    ) -> BoxFuture<'a, Result<EnvironmentFreshness, exec::Error>> {
        Box::pin(async move {
            self.probes.fetch_add(1, Ordering::SeqCst);
            self.fail()?;
            Ok(if source_id(self.now()) == source {
                EnvironmentFreshness::Unchanged
            } else {
                EnvironmentFreshness::Changed {
                    reason: "flake.nix changed".to_owned(),
                }
            })
        })
    }

    fn get(&self, identity: EnvironmentIdentity) -> Option<Arc<dyn KeptEnvironment>> {
        let kept = self.kept.lock().expect("lock").get(&identity).cloned()?;
        Some(kept)
    }

    fn identities(&self) -> Vec<EnvironmentIdentity> {
        self.kept.lock().expect("lock").keys().copied().collect()
    }

    fn release(&self, identity: EnvironmentIdentity) -> BoxFuture<'_, Result<(), exec::Error>> {
        Box::pin(async move {
            let mut kept = self.kept.lock().expect("lock");
            match kept.get(&identity) {
                None => Err(error(EnvironmentProblem::NotFound, "not kept")),
                Some(held) if Arc::strong_count(held) > 1 => {
                    Err(error(EnvironmentProblem::InUse, "in use"))
                }
                Some(_) => {
                    kept.remove(&identity);
                    Ok(())
                }
            }
        })
    }
}
