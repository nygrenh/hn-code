//! `follow --stream`: live tool output, workspace-action output and argument
//! text as NDJSON, each once, with gaps marked.

use serde_json::Value;

use crate::common::Env;
use crate::fake::{FakeMaster, Options};
use crate::live_script::{ACTION, ARGS_CALL, CALL};
use crate::script::{SESSION, TURN};

fn of_type<'a>(records: &'a [Value], kind: &str) -> Vec<&'a Value> {
    records
        .iter()
        .filter(|record| record["type"] == kind)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn stream_prints_tool_and_action_output_and_argument_deltas_once_with_gaps() {
    let fake = FakeMaster::start(Options {
        live_tools: true,
        ..Options::default()
    })
    .await;
    let env = Env::new();
    env.pair(&fake).await;
    let session = SESSION.to_string();
    let records = env
        .run_until(&["follow", "--stream", "--session", &session], |records| {
            records
                .iter()
                .any(|record| record["type"] == "tool_args_gap")
        })
        .await;

    let call = CALL.to_string();
    let output = of_type(&records, "output");
    let tool: Vec<_> = output
        .iter()
        .filter(|record| record["tool_call"] == call.as_str())
        .collect();
    // The split "é" is held back until its second byte arrives.
    let shape: Vec<_> = tool
        .iter()
        .map(|record| {
            (
                record["offset"].as_u64().unwrap(),
                record["len"].as_u64().unwrap(),
                record["gap"].as_bool().unwrap(),
                record["text"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        shape,
        [
            (0, 1, false, "h"),
            (1, 5, false, "éllo"),
            (100, 4, true, "tail")
        ]
    );
    assert!(
        tool.iter()
            .all(|record| record["turn"] == TURN.to_string().as_str()
                && record["stream"] == "stdout")
    );
    let gaps = of_type(&records, "output_gap");
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0]["tool_call"], call.as_str());

    let action: Vec<_> = output
        .iter()
        .filter(|record| record["item"] == ACTION.to_string().as_str())
        .collect();
    assert_eq!(action.len(), 1);
    assert_eq!(action[0]["text"], "building");
    assert_eq!(action[0]["offset"], 0);

    let args_call = ARGS_CALL.to_string();
    let args: Vec<(bool, &str)> = of_type(&records, "tool_args_delta")
        .iter()
        .map(|record| {
            assert_eq!(record["tool_call"], args_call.as_str());
            (
                record["gap"].as_bool().unwrap(),
                record["text"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(args, [(false, r#"{"pa"#), (true, r#"th"}"#)]);
    assert_eq!(of_type(&records, "tool_args_gap").len(), 1);
    // Durable records still print once; the running call is not final yet.
    assert_eq!(of_type(&records, "turn_started").len(), 1);
    assert!(of_type(&records, "tool_call").is_empty());
}
