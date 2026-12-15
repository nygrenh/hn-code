//! Finding a local model server from probe answers.

use hn_code_client_state::view::{
    LOCAL_SERVER_CANDIDATES, LocalModelListStatus, LocalModelView, LocalServerFinding,
    LocalServerScan, ProbedLocalModelsView,
};

fn listed(models: &[(&str, Option<u32>)]) -> Option<ProbedLocalModelsView> {
    Some(ProbedLocalModelsView {
        status: LocalModelListStatus::Listed,
        models: models
            .iter()
            .map(|(id, context)| LocalModelView {
                id: (*id).to_owned(),
                context_window_tokens: *context,
            })
            .collect(),
    })
}

fn status(status: LocalModelListStatus) -> Option<ProbedLocalModelsView> {
    Some(ProbedLocalModelsView {
        status,
        models: Vec::new(),
    })
}

#[test]
fn nothing_answering_is_none_found() {
    let mut scan = LocalServerScan::new();
    for url in LOCAL_SERVER_CANDIDATES {
        assert!(!scan.complete());
        scan.record(url, status(LocalModelListStatus::Unavailable));
    }
    assert!(scan.complete());
    assert_eq!(scan.finding(), LocalServerFinding::NoneFound);
}

#[test]
fn a_failed_probe_counts_as_no_answer() {
    let mut scan = LocalServerScan::new();
    scan.record(LOCAL_SERVER_CANDIDATES[0], None);
    assert_eq!(scan.finding(), LocalServerFinding::NoneFound);
}

#[test]
fn a_listing_server_is_found_with_reported_context_only() {
    let mut scan = LocalServerScan::new();
    scan.record(
        LOCAL_SERVER_CANDIDATES[1],
        listed(&[("a", Some(8192)), ("b", None)]),
    );
    let finding = scan.finding();
    assert_eq!(finding.base_url(), Some(LOCAL_SERVER_CANDIDATES[1]));
    assert_eq!(finding.context_window("a"), Some(8192));
    assert_eq!(finding.context_window("b"), None);
    assert_eq!(finding.context_window("missing"), None);
    assert!(finding.only_model().is_none());
}

#[test]
fn the_only_model_is_offered_for_preselection() {
    let mut scan = LocalServerScan::new();
    scan.record(LOCAL_SERVER_CANDIDATES[0], listed(&[("solo", Some(4096))]));
    let finding = scan.finding();
    assert_eq!(
        finding.only_model().map(|model| model.id.as_str()),
        Some("solo")
    );
}

#[test]
fn a_server_with_models_beats_one_that_needs_a_key() {
    let mut scan = LocalServerScan::new();
    scan.record(
        LOCAL_SERVER_CANDIDATES[0],
        status(LocalModelListStatus::AuthenticationFailed),
    );
    scan.record(LOCAL_SERVER_CANDIDATES[2], listed(&[("m", None)]));
    assert_eq!(scan.finding().base_url(), Some(LOCAL_SERVER_CANDIDATES[2]));
}

#[test]
fn a_server_that_needs_a_key_is_reported_as_such() {
    let mut scan = LocalServerScan::new();
    scan.record(
        LOCAL_SERVER_CANDIDATES[0],
        status(LocalModelListStatus::AuthenticationFailed),
    );
    assert_eq!(
        scan.finding(),
        LocalServerFinding::NeedsKey {
            base_url: LOCAL_SERVER_CANDIDATES[0].to_owned()
        }
    );
    assert_eq!(scan.finding().context_window("m"), None);
}

#[test]
fn a_server_without_listing_is_found_with_no_models() {
    let mut scan = LocalServerScan::new();
    scan.record(
        LOCAL_SERVER_CANDIDATES[3],
        status(LocalModelListStatus::Unsupported),
    );
    assert_eq!(
        scan.finding(),
        LocalServerFinding::Found {
            base_url: LOCAL_SERVER_CANDIDATES[3].to_owned(),
            models: Vec::new()
        }
    );
}

#[test]
fn a_later_answer_replaces_an_earlier_one() {
    let mut scan = LocalServerScan::new();
    let url = LOCAL_SERVER_CANDIDATES[0];
    scan.record(url, listed(&[("a", None)]));
    scan.record(url, status(LocalModelListStatus::Unavailable));
    assert_eq!(scan.finding(), LocalServerFinding::NoneFound);
}
