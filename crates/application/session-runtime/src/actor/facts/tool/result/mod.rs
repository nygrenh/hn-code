//! The typed result of a call as its event holds it.
use crate::prelude::*;

use agent::{FieldValue, Records, ScriptResult, Truncation};
use event_records::{
    BoundedText, BoundedVec, MAX_INLINE_RESULT_BYTES, MediaType, RESULT_MEDIA_TYPE, ResultContent,
    ResultField, ResultFields, ResultRecords, ResultScalar, ResultValue, ToolResult,
};

use crate::SessionBlobs;

/// Converts `result` without its text; fields too large for an event go to a blob.
pub(super) async fn place(
    blobs: &dyn SessionBlobs,
    result: &ScriptResult,
) -> Result<ToolResult, Error> {
    let fields = result
        .fields()
        .iter()
        .map(|(name, value)| {
            Ok(ResultField {
                name: bounded(name)?,
                value: value_record(value)?,
            })
        })
        .collect::<Result<_, Error>>()?;
    let fields = ResultFields::new(fields).map_err(invalid)?;
    let encoded = fields.encode().map_err(invalid)?;
    let fields = if encoded.len() <= MAX_INLINE_RESULT_BYTES {
        ResultContent::Inline(fields)
    } else {
        let media_type = MediaType::new(RESULT_MEDIA_TYPE).map_err(invalid)?;
        ResultContent::Blob(blobs.put(media_type, encoded).await?)
    };
    Ok(ToolResult {
        truncated: result.truncation() == Truncation::Truncated,
        reason: result.reason().map(bounded).transpose()?,
        fields,
    })
}

fn value_record(value: &FieldValue) -> Result<ResultValue, Error> {
    Ok(match value {
        FieldValue::List(items) => ResultValue::List(scalars(items)?),
        FieldValue::Records(records) => ResultValue::Records(records_record(records)?),
        scalar => ResultValue::Scalar(scalar_record(scalar)?),
    })
}

fn records_record(records: &Records) -> Result<ResultRecords, Error> {
    let names = records
        .names()
        .iter()
        .map(|name| bounded(name))
        .collect::<Result<_, _>>()?;
    let rows = records
        .rows()
        .iter()
        .map(|row| scalars(row))
        .collect::<Result<_, _>>()?;
    Ok(ResultRecords {
        names: BoundedVec::new(names).map_err(invalid)?,
        rows: BoundedVec::new(rows).map_err(invalid)?,
    })
}

fn scalars<const N: usize>(values: &[FieldValue]) -> Result<BoundedVec<ResultScalar, N>, Error> {
    let values = values.iter().map(scalar_record).collect::<Result<_, _>>()?;
    BoundedVec::new(values).map_err(invalid)
}

fn scalar_record(value: &FieldValue) -> Result<ResultScalar, Error> {
    Ok(match value {
        FieldValue::Null => ResultScalar::Null,
        FieldValue::Bool(value) => ResultScalar::Bool(*value),
        FieldValue::Int(value) => ResultScalar::Int(*value),
        FieldValue::Text(text) => ResultScalar::Text(bounded(text)?),
        FieldValue::List(_) | FieldValue::Records(_) => {
            return Err(session_runtime_err!(Internal, "result lists cannot nest"));
        }
    })
}

fn bounded<const N: usize>(text: &str) -> Result<BoundedText<N>, Error> {
    BoundedText::new(text).map_err(invalid)
}

fn invalid(source: event_records::Error) -> Error {
    session_runtime_err!(Internal, "tool result is out of bounds", source)
}
