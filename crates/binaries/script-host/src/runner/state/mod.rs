use crate::prelude::*;

use std::io::{Read, Write};

use frame_protocol::{MAX_FILE_PATH_BYTES, Message, StateOperation, Value};
use monty::FunctionCall;
use monty_types::{ExcType, MontyException};

use crate::{
    values::{Export, path_text},
    wire::Wire,
};

pub(super) fn operation(name: &str) -> Option<StateOperation> {
    match name {
        "store" => Some(StateOperation::Store),
        "load" => Some(StateOperation::Load),
        "delete" => Some(StateOperation::Delete),
        "describe_tool" => Some(StateOperation::DescribeTool),
        "read_output" => Some(StateOperation::ReadOutput),
        "recall" => Some(StateOperation::Recall),
        "recent_calls" => Some(StateOperation::RecentCalls),
        "propose_plan" => Some(StateOperation::ProposePlan),
        _ => None,
    }
}

pub(super) fn invoke<R: Read, W: Write>(
    wire: &mut Wire<R, W>,
    operation: StateOperation,
    call: &FunctionCall,
) -> Result<Result<Value, MontyException>, Error> {
    // Only the call shows whether the plan is a text or a file.
    let operation = match call.args.args().nth(1) {
        Some(plan) if operation == StateOperation::ProposePlan && path_text(plan).is_some() => {
            StateOperation::ProposePlanFile
        }
        _ => operation,
    };
    let (key, value) = match parse(operation, call) {
        Ok(data) => data,
        Err(error) => {
            let kind = match error.kind() {
                ErrorKind::Nesting => ExcType::ValueError,
                _ => ExcType::TypeError,
            };
            return Ok(Err(MontyException::new(kind, Some(error.to_string()))));
        }
    };
    let request_id = wire.request_id();
    wire.send(Message::State {
        request_id,
        operation,
        key,
        value,
    })?;
    let Message::StateResult {
        request_id: result_id,
        result,
    } = wire.receive()?
    else {
        return Err(host_err!(Protocol, "missing state result"));
    };
    if result_id != request_id {
        return Err(host_err!(Protocol, "state result identity mismatch"));
    }
    super::resume(wire)?;
    Ok(result.map_err(super::execute::raised))
}

/// The keywords `operation` takes.
const fn keywords(operation: StateOperation) -> &'static [&'static str] {
    match operation {
        StateOperation::ReadOutput => &["offset", "limit"],
        StateOperation::RecentCalls => &["tool", "contains", "script_id", "limit"],
        _ => &[],
    }
}

fn parse(operation: StateOperation, call: &FunctionCall) -> Result<(String, Option<Value>), Error> {
    let mut args = call.args.args();
    let key = if operation == StateOperation::RecentCalls {
        String::new()
    } else {
        args.next()
            .and_then(|value| value.as_str())
            .ok_or_else(|| host_err!(Value, "the first argument must be a string"))?
            .to_owned()
    };
    let mut export = Export::stored(256 * 1024);
    let mut value = match operation {
        StateOperation::Store => Some(
            export.value(
                args.next()
                    .ok_or_else(|| host_err!(Value, "store requires a value"))?,
            )?,
        ),
        StateOperation::ProposePlan => Some(
            export
                .value(args.next().ok_or_else(|| {
                    host_err!(Value, "propose_plan requires a title and a plan")
                })?)?,
        ),
        StateOperation::ProposePlanFile => {
            let path = args.next().and_then(path_text);
            let path = path.filter(|path| path.len() <= MAX_FILE_PATH_BYTES);
            let path = path.ok_or_else(|| host_err!(Value, "the path is too long"))?;
            Some(Value::String(path.to_owned()))
        }
        _ => None,
    };
    if args.next().is_some() {
        return Err(host_err!(Value, "too many positional arguments"));
    }
    let allowed = keywords(operation);
    let mut fields = Vec::new();
    for (name, value) in call.args.kwargs() {
        let name = name
            .as_str()
            .filter(|name| allowed.contains(name))
            .ok_or_else(|| host_err!(Value, "unknown keyword argument"))?;
        fields.push((name.to_owned(), export.value(value)?));
    }
    if !allowed.is_empty() {
        value = Some(Value::Map(fields));
    }
    Ok((key, value))
}
