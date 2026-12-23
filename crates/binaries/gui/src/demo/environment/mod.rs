//! A sample command environment: an old capture in use, and a newer one that waits.
use crate::prelude::*;

use client_state::re_exports::{EnvironmentIdentity, ProjectId, SourceIdentity, Timestamp};
use client_state::view::{
    ActiveEnvironmentView, Actor, CaptureStateView, CapturedEnvironmentView, EnvironmentProblem,
    EnvironmentSourceView, EnvironmentStateView, EnvironmentStatus, ProjectEnvironmentView, Q,
    StaleSource,
};

use crate::environment::{EnvironmentPage, Settings, Step};

fn inputs() -> Vec<String> {
    vec!["nix".into(), "rust-toolchain.toml".into()]
}

fn variables() -> Vec<String> {
    ["CC", "PATH", "PKG_CONFIG_PATH"].map(str::to_owned).into()
}

/// Capture number `n`, of source number `n`.
pub(crate) fn captured(n: u8, at: Timestamp) -> CapturedEnvironmentView {
    CapturedEnvironmentView {
        identity: EnvironmentIdentity::from_bytes([n; 32]),
        source: SourceIdentity::from_bytes([n; 32]),
        shell: "default".into(),
        inputs: inputs(),
        commit: format!("{n:02x}").repeat(20),
        system: "x86_64-linux".into(),
        variables: variables(),
        captured_at: at,
    }
}

/// What a capture of source number `n` would read.
pub(crate) fn source(project: Q<ProjectId>, n: u8) -> EnvironmentSourceView {
    EnvironmentSourceView {
        project,
        source: SourceIdentity::from_bytes([n; 32]),
        commit: format!("{n:02x}").repeat(20),
        inputs: inputs(),
        files: [
            "flake.lock",
            "flake.nix",
            "nix/shell.nix",
            "rust-toolchain.toml",
        ]
        .map(str::to_owned)
        .into(),
        files_total: 4,
        variables: variables(),
    }
}

/// Commands use capture 1; capture 2 waits when `waiting`.
pub(crate) fn environment(
    project: Q<ProjectId>,
    at: Timestamp,
    capture: CaptureStateView,
    waiting: bool,
) -> ProjectEnvironmentView {
    ProjectEnvironmentView {
        project,
        status: EnvironmentStatus::Ready,
        state: Some(EnvironmentStateView {
            revision: 4,
            shell: "default".into(),
            inputs: inputs(),
            captured: Some(captured(if waiting { 2 } else { 1 }, at)),
            active: Some(ActiveEnvironmentView {
                captured: captured(1, at),
                stale: StaleSource::Refuse,
                activated_at: at,
                activated_by: Actor::Master,
            }),
            capture,
            updated_at: at,
        }),
    }
}

/// The page in its main states.
pub(crate) fn pages(project: Q<ProjectId>) -> Result<Vec<EnvironmentPage>, Error> {
    let at = super::at(-30)?;
    let page = |view: Option<ProjectEnvironmentView>, step| {
        let mut page = EnvironmentPage::new(project);
        page.view = view;
        page.step = step;
        page
    };
    let failed = CaptureStateView::Failed {
        problem: EnvironmentProblem::Evaluation,
        message: "attribute devShells.x86_64-linux.default is missing".into(),
        at,
    };
    let running = CaptureStateView::Running {
        source: SourceIdentity::from_bytes([3; 32]),
        at,
        by: Actor::Master,
    };
    let unset = ProjectEnvironmentView {
        project,
        status: EnvironmentStatus::Baseline,
        state: None,
    };
    let view = |capture, waiting| Some(environment(project, at, capture, waiting));
    let mut unavailable = environment(project, at, CaptureStateView::Idle, false);
    unavailable.status = EnvironmentStatus::Unavailable;

    let mut stale = page(view(failed, true), Step::Overview);
    stale.inspected = Some(Ok(source(project, 3)));
    let mut review = page(view(CaptureStateView::Idle, false), Step::Source);
    review.inspected = Some(Ok(source(project, 3)));
    let next = EnvironmentIdentity::from_bytes([2; 32]);
    let approve = Step::Capture(next, StaleSource::Refuse);
    let approve = page(view(CaptureStateView::Idle, true), approve);
    let settings = Step::Settings(Settings::new(None));
    Ok(vec![
        stale,
        review,
        approve,
        page(view(running, false), Step::Overview),
        page(Some(unavailable), Step::Overview),
        page(Some(unset.clone()), Step::Overview),
        page(Some(unset), settings),
        page(view(CaptureStateView::Idle, false), Step::Clear),
    ])
}
