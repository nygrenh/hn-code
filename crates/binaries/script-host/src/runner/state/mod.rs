use crate::prelude::*;

use std::io::{Read, Write};

use frame_protocol::{Message, StateOperation, Value};
use monty::FunctionCall;
use monty_types::{ExcType, MontyException};

use crate::{values::Export, wire::Wire};

pub(super) fn operation(name: &str) -> Option<StateOperation> {
    match name {
        "store" => Some(StateOperation::Store),
        "load" => Some(StateOperation::Load),
        "delete" => Some(StateOperation::Delete),
        "describe_tool" => Some(StateOperation::DescribeTool),
        "read_output" => Some(StateOperation::ReadOutput),
        _ => None,
    }
}

pub(super) fn invoke<R: Read, W: Write>(
    wire: &mut Wire<R, W>,
    operation: StateOperation,
    call: &FunctionCall,
) -> Result<Result<Value, MontyException>, Error> {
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
    let request_id = u64::from(call.call_id);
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

fn parse(operation: StateOperation, call: &FunctionCall) -> Result<(String, Option<Value>), Error> {
    let mut args = call.args.args();
    let key = args
        .next()
        .and_then(|value| value.as_str())
        .ok_or_else(|| host_err!(Value, "state operation requires a string key"))?
        .to_owned();
    let mut export = Export::stored(256 * 1024);
    let value = match operation {
        StateOperation::Store => Some(
            export.value(
                args.next()
                    .ok_or_else(|| host_err!(Value, "store requires a value"))?,
            )?,
        ),
        StateOperation::ReadOutput => {
            let mut fields = Vec::new();
            for (name, value) in call.args.kwargs() {
                let name = name
                    .as_str()
                    .ok_or_else(|| host_err!(Value, "invalid argument name"))?;
                if !matches!(name, "kind" | "offset" | "limit" | "cursor") {
                    return Err(host_err!(Value, "unknown read_output argument"));
                }
                fields.push((name.to_owned(), export.value(value)?));
            }
            Some(Value::Map(fields))
        }
        _ => None,
    };
    if args.next().is_some()
        || (operation != StateOperation::ReadOutput && call.args.kwargs().next().is_some())
    {
        return Err(host_err!(Value, "unexpected state operation argument"));
    }
    Ok((key, value))
}
