//! A fake `run_script` whose source is JSON: `[name, args]`, a gathered list of those, or
//! an object of store, read and call steps run in a fixed order.
use crate::prelude::*;

use std::sync::Arc;

use agent::{
    ByteRange, CallableSet, CorrelationKey, DelegatedTool, OutputHandle, PageCursor, ScriptContext,
    StaticToolRegistry, StoreKey, StoreOp, StoreValue, SubCallOutcome, SubCallRequest,
    SubCallStatus, Tool, ToolArgs, ToolComposition, ToolDescriptor, ToolName, ToolOutcome,
    ToolStatus,
};
use base::BoxFuture;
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

/// Runs, in this order: `put`, `load`, `absent`, `read`, `refused`, `missing`, `list`, `unlisted`, `calls` in gathers of
/// `batch`, all of them `repeat` times, `fail`.
async fn steps(context: &ScriptContext<'_>, code: &Value) -> Result<ToolStatus, agent::Error> {
    let key = StoreKey::try_new("fixture")?;
    if let Some(value) = code.get("put") {
        let value = StoreValue::try_new(serde_json::to_vec(value).expect("fixture value"))?;
        let key = key.clone();
        context.store().stage(StoreOp::Put { key, value })?;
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
    if let Some(turn) = code.get("list").and_then(Value::as_str) {
        list(context, turn.parse().expect("turn id")).await?;
    }
    if let Some([turn, call]) = code
        .get("unlisted")
        .map(|ids| serde_json::from_value::<[String; 2]>(ids.clone()).expect("ids"))
    {
        let turn = turn.parse().expect("turn id");
        let call = OutputHandle::grant(call.parse().expect("call id"));
        let scripts = context.reads().read_scripts(turn, None, LIST_BYTES).await;
        let calls = context.reads().read_calls(call, None, LIST_BYTES).await;
        assert!(scripts.is_err() && calls.is_err(), "a sibling was listed");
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

/// Room for about two rows.
const LIST_BYTES: u32 = 10 * 1024;

/// Prints a line for every script of `turn` and every call each made.
async fn list(
    context: &ScriptContext<'_>,
    turn: agent::re_exports::TurnId,
) -> Result<(), agent::Error> {
    let reads = context.reads();
    let mut cursor = None;
    let mut scripts = Vec::new();
    loop {
        let page = reads
            .read_scripts(turn, cursor.as_ref(), LIST_BYTES)
            .await?;
        scripts.extend(page.rows);
        assert!(page.next.is_some() || scripts.len() == page.total as usize);
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    for script in scripts {
        let parent = OutputHandle::grant(script.call_id);
        let print = |text: String| context.output().print(&text);
        print(format!("script {:?} {:?}\n", script.state, script.children));
        let mut pages = 0;
        loop {
            let page = reads
                .read_calls(parent, cursor.as_ref(), LIST_BYTES)
                .await?;
            pages += 1;
            for row in &page.rows {
                let capture = row
                    .capture
                    .map(|capture| (capture.state, capture.captured_bytes));
                print(format!(
                    "{} {} {:?} {} {capture:?}\n",
                    row.ordinal, row.tool, row.state, row.started
                ));
            }
            cursor = page.next;
            let Some(next) = &cursor else { break };
            reads
                .read_scripts(turn, Some(next), LIST_BYTES)
                .await
                .expect_err("refused");
            let forged = PageCursor::try_new(next.as_str().replace("calls", "scripts"))?;
            reads
                .read_calls(parent, Some(&forged), LIST_BYTES)
                .await
                .expect_err("refused");
        }
        print(format!("pages {pages}\n"));
        reads
            .read_calls(parent, None, 1)
            .await
            .expect_err("refused");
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
    let outcomes = futures_util::future::join_all(tickets).await;
    let failed = outcomes
        .iter()
        .find(|result| result.status() != SubCallStatus::Ok);
    Ok(failed
        .map(SubCallOutcome::diagnostic)
        .map_or(ToolStatus::Ok, |text| ToolStatus::Error {
            message: text.to_owned(),
        }))
}
