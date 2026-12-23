//! A project environment tests switch, as an activation would.
use crate::prelude::*;

use std::sync::{Arc, Mutex};

use base::BoxFuture;
use exec::{CommandEnvironment, Environment, EnvironmentIdentity, KeptEnvironment, SourceIdentity};
use turn_engine::EnvironmentAnswer;

use crate::CommandEnvironments;

#[derive(Debug)]
pub(crate) struct Kept(pub(crate) u8);

impl KeptEnvironment for Kept {
    fn identity(&self) -> EnvironmentIdentity {
        EnvironmentIdentity::from_bytes([self.0; 32])
    }
    fn source(&self) -> SourceIdentity {
        SourceIdentity::from_bytes([self.0; 32])
    }
    fn commit(&self) -> &str {
        "commit"
    }
    fn system(&self) -> &str {
        "system"
    }
    fn variables(&self) -> Vec<String> {
        vec!["MARK".to_owned()]
    }
    fn environment(&self) -> Result<Environment, exec::Error> {
        Environment::standard().set("MARK", self.0.to_string())
    }
}

/// The baseline until [`Self::activate`].
#[derive(Default)]
pub(crate) struct FakeEnvironments {
    active: Arc<Mutex<Option<Arc<Kept>>>>,
}

impl FakeEnvironments {
    pub(crate) fn activate(&self, kept: Option<Arc<Kept>>) {
        *self.active.lock().expect("lock") = kept;
    }
}

impl CommandEnvironments for FakeEnvironments {
    fn acquire(&self) -> BoxFuture<'_, EnvironmentAnswer> {
        let kept = self.active.lock().expect("lock").clone();
        let identity = kept.as_ref().map(|kept| kept.identity());
        let active = Arc::clone(&self.active);
        let check = Arc::new(move || {
            let now = active.lock().expect("lock");
            now.as_ref().map(|kept| kept.identity()) == identity
        });
        let environment = match kept {
            None => CommandEnvironment::baseline(check),
            Some(kept) => CommandEnvironment::captured(kept, check).expect("usable"),
        };
        Box::pin(async move { EnvironmentAnswer::Ready(environment) })
    }
}
