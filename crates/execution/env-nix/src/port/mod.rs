//! The `exec` environment port over [`NixEnvironments`].
use crate::prelude::*;

use std::sync::Arc;

use base::BoxFuture;
use exec::{
    Environment, EnvironmentControl, EnvironmentFreshness, EnvironmentProblem, EnvironmentSpec,
    EnvironmentStore, KeptEnvironment, SourceReport,
};
use integrity_base::{EnvironmentIdentity, SourceIdentity};

use crate::{
    CapturedEnvironment, Control, Freshness, InputSet, NixEnvironments, ShellRequest,
    VariableAllowlist,
};

impl EnvironmentStore for NixEnvironments {
    fn inspect<'a>(
        &'a self,
        spec: &'a EnvironmentSpec,
        control: EnvironmentControl,
    ) -> BoxFuture<'a, Result<SourceReport, exec::Error>> {
        Box::pin(async move {
            let request = request(spec)?;
            let snapshot = Self::inspect(self, &request, &bounds(control))
                .await
                .map_err(into_port)?;
            Ok(SourceReport {
                identity: snapshot.identity(),
                commit: snapshot.revision().to_owned(),
                inputs: snapshot.inputs().paths().map(str::to_owned).collect(),
                files: snapshot.files().map(str::to_owned).collect(),
                variables: request.variables().names().map(str::to_owned).collect(),
            })
        })
    }

    fn capture<'a>(
        &'a self,
        spec: &'a EnvironmentSpec,
        source: SourceIdentity,
        control: EnvironmentControl,
    ) -> BoxFuture<'a, Result<Arc<dyn KeptEnvironment>, exec::Error>> {
        Box::pin(async move {
            let request = request(spec)?;
            let control = bounds(control);
            let snapshot = Self::inspect(self, &request, &control)
                .await
                .map_err(into_port)?;
            if snapshot.identity() != source {
                return Err(exec::Error::new(
                    exec::ErrorKind::Environment {
                        problem: EnvironmentProblem::SourceChanged,
                    },
                    "the declared inputs changed since they were inspected",
                ));
            }
            let kept = Self::capture(self, &request, Arc::new(snapshot), &control)
                .await
                .map_err(into_port)?;
            Ok(kept as Arc<dyn KeptEnvironment>)
        })
    }

    fn probe<'a>(
        &'a self,
        spec: &'a EnvironmentSpec,
        source: SourceIdentity,
        control: EnvironmentControl,
    ) -> BoxFuture<'a, Result<EnvironmentFreshness, exec::Error>> {
        Box::pin(async move {
            let request = request(spec)?;
            let freshness = Self::probe(self, &request, source, &bounds(control))
                .await
                .map_err(into_port)?;
            Ok(match freshness {
                Freshness::Unchanged => EnvironmentFreshness::Unchanged,
                Freshness::Changed { reason } => EnvironmentFreshness::Changed { reason },
            })
        })
    }

    fn get(&self, identity: EnvironmentIdentity) -> Option<Arc<dyn KeptEnvironment>> {
        Self::get(self, identity).map(|kept| kept as Arc<dyn KeptEnvironment>)
    }

    fn identities(&self) -> Vec<EnvironmentIdentity> {
        Self::identities(self)
    }

    fn release(&self, identity: EnvironmentIdentity) -> BoxFuture<'_, Result<(), exec::Error>> {
        Box::pin(async move { Self::release(self, identity).await.map_err(into_port) })
    }
}

impl KeptEnvironment for CapturedEnvironment {
    fn identity(&self) -> EnvironmentIdentity {
        Self::identity(self)
    }

    fn source(&self) -> SourceIdentity {
        Self::source(self)
    }

    fn commit(&self) -> &str {
        self.revision()
    }

    fn system(&self) -> &str {
        Self::system(self)
    }

    fn variables(&self) -> Vec<String> {
        Self::variables(self)
            .map(|(name, _)| name.to_owned())
            .collect()
    }

    fn environment(&self) -> Result<Environment, exec::Error> {
        Self::environment(self).map_err(into_port)
    }
}

/// Uses the fixed variable list: projects cannot add names.
fn request(spec: &EnvironmentSpec) -> Result<ShellRequest, exec::Error> {
    InputSet::new(spec.inputs.iter().cloned())
        .and_then(|inputs| {
            ShellRequest::new(
                &spec.root,
                &spec.shell,
                inputs,
                VariableAllowlist::default(),
            )
        })
        .map_err(into_port)
}

fn bounds(control: EnvironmentControl) -> Control {
    Control::new(control.cancellation, control.deadline)
}

/// Maps to the port error, keeping this crate's error as the source.
fn into_port(error: Error) -> exec::Error {
    use EnvironmentProblem as P;
    let problem = match error.kind() {
        ErrorKind::InvalidRequest => P::InvalidRequest,
        ErrorKind::Unavailable => P::Unavailable,
        ErrorKind::UnsupportedPlatform => P::UnsupportedPlatform,
        ErrorKind::UnsupportedVersion => P::UnsupportedVersion,
        ErrorKind::DirtySource => P::DirtySource,
        ErrorKind::UnpinnedSource => P::UnpinnedSource,
        ErrorKind::TooLarge => P::TooLarge,
        ErrorKind::Evaluation => P::Evaluation,
        ErrorKind::InvalidOutput => P::InvalidOutput,
        ErrorKind::Secret => P::Secret,
        ErrorKind::TimedOut => P::TimedOut,
        ErrorKind::Cancelled => P::Cancelled,
        ErrorKind::Cleanup => P::Cleanup,
        ErrorKind::InUse => P::InUse,
        ErrorKind::NotFound => P::NotFound,
        ErrorKind::Io => P::Io,
    };
    let message = error.message().to_owned();
    error_base::translate(error, exec::ErrorKind::Environment { problem }, message)
}

const _: () = {
    const fn assert_store<T: EnvironmentStore + 'static>() {}
    assert_store::<NixEnvironments>();
};
