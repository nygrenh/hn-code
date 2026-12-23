//! Bounds of the environment bodies; both codecs fit a frame at them.
use hn_code_protocol::*;

use crate::samples::{environment_source, project_environment, s};

fn field(result: Result<(), Error>) -> &'static str {
    match result.expect_err("over a bound").kind() {
        ErrorKind::Bound { field, .. } => field,
        other => panic!("unexpected kind {other:?}"),
    }
}

#[test]
fn environment_lists_are_bounded_one_by_one_and_together() {
    let configure = |inputs: Vec<String>| ConfigureEnvironment {
        project_id: re_exports::ProjectId::from_bytes([1; 16]),
        expected_revision: None,
        shell: s(4),
        inputs,
    };
    configure(vec![s(1_024); 8])
        .validate()
        .expect("at the bound");
    let too_many = vec![s(1); MAX_ENVIRONMENT_INPUTS + 1];
    for inputs in [too_many, vec![s(1_025)], vec![s(1_024); 9], vec![s(0)]] {
        assert_eq!(field(configure(inputs).validate()), "inputs");
    }

    let source = environment_source();
    source.validate().expect("at the bounds");
    let over = EnvironmentSource {
        files: vec![s(1); MAX_ENVIRONMENT_FILES + 1],
        ..source.clone()
    };
    assert_eq!(field(over.validate()), "files");
    let miscounted = EnvironmentSource {
        files: vec![s(1); 2],
        files_total: 1,
        ..source
    };
    assert_eq!(field(miscounted.validate()), "files_total");
}

#[test]
fn a_capture_message_and_an_unknown_field_are_refused() {
    let mut info = project_environment();
    let mut json = serde_json::to_value(&info).expect("json");
    json["environment"]["variables"] = serde_json::json!({"TOKEN": "x"});
    serde_json::from_value::<ProjectEnvironmentInfo>(json).expect_err("values are never sent");
    if let Some(environment) = &mut info.environment {
        environment.capture = EnvironmentCaptureW::Failed {
            problem: EnvironmentProblemW::EVALUATION,
            message: s(MAX_ENVIRONMENT_MESSAGE + 1),
            at_ms: UnixMillis(0),
        };
    }
    assert_eq!(field(info.validate()), "message");
}
