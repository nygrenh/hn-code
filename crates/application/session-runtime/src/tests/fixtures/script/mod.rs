//! A fake `run_script` whose source is JSON: `[name, args]`, a gathered list of those, or
//! an object of store, read and call steps run in a fixed order.
use crate::prelude::*;

use std::sync::Arc;

use agent::{
    ByteRange, CallableSet, CorrelationKey, DelegatedTool, FileData, FileForm, FilePlace,
    FileReply, FileRequest, OutputHandle, ScratchChange, ScriptContext, StaticToolRegistry,
    StoreKey, StoreOp, StoreValue, SubCallOutcome, SubCallRequest, SubCallStatus, Tool, ToolArgs,
    ToolComposition, ToolDescriptor, ToolName, ToolOutcome, ToolStatus,
};
use base::BoxFuture;
use runtime_base::CancellationToken;
use serde_json::Value;

struct Script(ToolDescriptor);

pub(super) fn composition(tools: Vec<Arc<dyn Tool>>) -> Arc<ToolComposition> {
    let descriptor = ToolDescriptor::try_new_delegated(
        ToolName::try_new("run_script").expect("name"),
        "test script",
        "{\"type\":\"object\"}",
    )
    .expect("descriptor");
    Arc::new(
        ToolComposition::try_new(
            Arc::new(StaticToolRegistry::try_new(tools).expect("registry")),
            Arc::new(Script(descriptor)),
        )
        .expect("composition"),
    )
}

impl DelegatedTool for Script {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.0
    }

    fn prompt_fragment(&self, callables: &CallableSet) -> Result<String, agent::Error> {
        let names: Vec<_> = callables
            .descriptors()
            .iter()
            .map(|tool| tool.name().as_str())
            .collect();
        Ok(format!("callable: {}", names.join(",")))
    }

    fn invoke<'a>(
        &'a self,
        context: ScriptContext<'a>,
    ) -> BoxFuture<'a, Result<ToolOutcome, agent::Error>> {
        Box::pin(async move {
            let code: Value =
                serde_json::from_str(context.source().as_str()).expect("fixture script");
            let status = match &code {
                Value::Object(_) => steps(&context, &code).await?,
                Value::Array(calls) if calls.first().is_some_and(Value::is_array) => {
                    gather(&context, &code, 0).await?
                }
                _ => gather(&context, &Value::Array(vec![code]), 0).await?,
            };
            Ok(ToolOutcome::new(status, "fixture script"))
        })
    }
}

/// Runs, in this order: `put`, `plan`, `load`, `absent`, `read`, `refused`, `missing`, `list`,
/// `subjects`, `unlisted`, `files`, `calls` in gathers of `batch`, all of them `repeat` times, `fail`.
async fn steps(context: &ScriptContext<'_>, code: &Value) -> Result<ToolStatus, agent::Error> {
    let key = StoreKey::try_new("fixture")?;
    if let Some(value) = code.get("put") {
        let value = StoreValue::try_new(serde_json::to_vec(value).expect("fixture value"))?;
        let key = key.clone();
        context.store().stage(StoreOp::Put { key, value })?;
    }
    if let Some(plan) = code.get("plan").and_then(Value::as_str) {
        let proposals = context.proposals().expect("the turn is in Plan first mode");
        proposals.propose("Add retry", plan)?;
    }
    if let Some(expected) = code.get("load") {
        let actual = context.store().load(&key).await?.expect("stored value");
        let expected = serde_json::to_vec(expected).expect("fixture value");
        assert_eq!(actual.as_bytes(), expected);
        context.output().print("restored store");
    }
    if code.get("absent").is_some() {
        assert!(context.store().load(&key).await?.is_none());
    }
    if let Some(id) = code.get("read").and_then(Value::as_str) {
        let whole = read(context, id, 0).await?;
        context
            .output()
            .print(&String::from_utf8_lossy(whole.bytes()));
        let past = read(context, id, whole.total() + 10).await?;
        assert!(past.bytes().is_empty() && past.total() == whole.total());
    }
    if let Some(id) = code.get("refused").and_then(Value::as_str) {
        assert!(read(context, id, 0).await.is_err(), "{id} was readable");
    }
    if let Some(id) = code.get("missing").and_then(Value::as_str) {
        let lost = read(context, id, 0).await?;
        assert!(lost.bytes().is_empty() && lost.total() == 0);
        assert_eq!(lost.capture().state, agent::CaptureState::Missing);
    }
    if code.get("list").is_some() {
        list(context).await?;
    }
    if code.get("subjects").is_some() {
        for script in context
            .reads()
            .find_calls(agent::CallQuery {
                tool: Some("run_script".to_owned()),
                limit: 1,
                ..agent::CallQuery::default()
            })
            .await?
        {
            context.output().print(&script.subject);
        }
    }
    if let Some(id) = code.get("unlisted").and_then(Value::as_str) {
        let query = agent::CallQuery {
            id: Some(agent::CallIdPrefix::parse(id)?),
            limit: 1,
            ..agent::CallQuery::default()
        };
        let found = context.reads().find_calls(query).await?;
        let call = OutputHandle::grant(id.parse().expect("call id"));
        let refused = context.reads().read_result(call).await;
        let refused = refused.expect_err("a sibling's result was read");
        assert!(found.is_empty() && refused.message().contains("another branch"));
    }
    let files = code.get("files").and_then(Value::as_array);
    for step in files.into_iter().flatten() {
        let step: Vec<String> = serde_json::from_value(step.clone()).expect("file step");
        file_step(context, &step).await;
    }
    let calls = code.get("calls").and_then(Value::as_array);
    let calls = calls.cloned().unwrap_or_default();
    let count = |name, default| {
        let value = code.get(name).and_then(Value::as_u64);
        value.map_or(default, |value| usize::try_from(value).expect("count"))
    };
    let mut status = ToolStatus::Ok;
    let mut key = 0;
    for _ in 0..count("repeat", 1) {
        for batch in calls.chunks(count("batch", calls.len().max(1))) {
            let ended = gather(context, &Value::Array(batch.to_vec()), key).await?;
            key += batch.len();
            if ended != ToolStatus::Ok {
                status = ended;
            }
        }
    }
    if code.get("fail").and_then(Value::as_bool) == Some(true) {
        status = ToolStatus::Error {
            message: "script failed".to_owned(),
        };
    }
    Ok(status)
}

/// Runs `[operation, path, text]`: `text` is what is written, or what is read or refused.
/// `SCRATCH` in a path stands for the scratch folder.
async fn file_step(context: &ScriptContext<'_>, step: &[String]) {
    let [operation, path, text] = step else {
        panic!("invalid file step: {step:?}");
    };
    let files = context.files().expect("files");
    let path = path.replace("SCRATCH", &files.folders().scratch);
    let place = files.locate(&path);
    let request = match (operation.as_str(), place) {
        ("write" | "unwritten", Ok(FilePlace::Scratch(path))) => {
            let data = FileData::Text(text.clone());
            FileRequest::Change(ScratchChange::Write { path, data })
        }
        (_, Ok(place)) => {
            let form = FileForm::Text;
            FileRequest::Read { place, form }
        }
        (_, Err(error)) => panic!("{path}: {error}"),
    };
    let answer = files.call(request, CancellationToken::new()).await;
    match (operation.as_str(), answer) {
        ("read", Ok(FileReply::Text(found))) => assert_eq!(&found, text, "{path}"),
        ("write", Ok(FileReply::Written(_))) => {}
        ("unwritten" | "unread", Err(error)) => {
            assert!(error.text().contains(text), "{path}: {error}");
        }
        (_, answer) => panic!("{step:?}: {answer:?}"),
    }
}

/// Prints a line for every earlier script of the branch and every call each made.
async fn list(context: &ScriptContext<'_>) -> Result<(), agent::Error> {
    let find = |tool: Option<&str>, script| {
        context.reads().find_calls(agent::CallQuery {
            tool: tool.map(str::to_owned),
            script,
            limit: 3,
            ..agent::CallQuery::default()
        })
    };
    for script in find(Some("run_script"), None).await? {
        let print = |text: String| context.output().print(&text);
        print(format!("script {:?} {}\n", script.state, script.this_turn));
        for row in find(None, Some(script.call_id)).await? {
            print(format!(
                "{} {:?} {} {}\n",
                row.tool, row.state, row.started, row.changes_since
            ));
        }
    }
    Ok(())
}

async fn read(
    context: &ScriptContext<'_>,
    id: &str,
    offset: u64,
) -> Result<agent::RangeRead, agent::Error> {
    let handle = OutputHandle::grant(id.parse().expect("call id"));
    let range = ByteRange::try_new(offset, 1024)?;
    context.reads().read_range(handle, range).await
}

/// Submits every call before awaiting any.
async fn gather(
    context: &ScriptContext<'_>,
    calls: &Value,
    first_key: usize,
) -> Result<ToolStatus, agent::Error> {
    let calls: Vec<[String; 2]> = serde_json::from_value(calls.clone()).expect("fixture calls");
    let mut tickets = Vec::new();
    for (index, [name, args]) in calls.into_iter().enumerate() {
        let request = SubCallRequest::new(
            ToolName::try_new(name)?,
            ToolArgs::try_new(args)?,
            None,
            CorrelationKey::new((first_key + index) as u64),
        );
        tickets.push(context.sub_calls().submit(request).await?.outcome());
    }
    context.work().rest();
    let outcomes = futures_util::future::join_all(tickets).await;
    context.work().resume().await?;
    let failed = outcomes
        .iter()
        .find(|result| result.status() != SubCallStatus::Ok);
    Ok(failed
        .map(SubCallOutcome::diagnostic)
        .map_or(ToolStatus::Ok, |text| ToolStatus::Error {
            message: text.to_owned(),
        }))
}
