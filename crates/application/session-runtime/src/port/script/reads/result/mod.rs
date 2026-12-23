//! The typed result of a call, rebuilt from what its event stored.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::{FieldValue, Records, ScriptResult, Truncation};
use event_records::{BlobRef, ResultContent, ResultFields, ResultScalar, ResultValue, ToolResult};
use session::re_exports::BlobDigest;
use tokio::time::timeout;

use super::{super::Resources, lost, timed_out, unreadable};

impl Resources {
    /// Rebuilds the result without its text.
    pub(super) async fn structure(&self, stored: ToolResult) -> Result<ScriptResult, agent::Error> {
        let fields = match stored.fields {
            ResultContent::Inline(fields) => fields,
            ResultContent::Blob(blob) => self.fields(&blob).await?,
        };
        let truncation = if stored.truncated {
            Truncation::Truncated
        } else {
            Truncation::Complete
        };
        let mut result = ScriptResult::new(truncation);
        if let Some(reason) = &stored.reason {
            result = result.with_reason(reason.as_str())?;
        }
        for field in fields.as_slice() {
            result = result.with_field(field.name.as_str(), value(&field.value)?)?;
        }
        Ok(result)
    }

    async fn fields(&self, blob: &BlobRef) -> Result<ResultFields, agent::Error> {
        let size = usize::try_from(blob.size).map_err(unreadable)?;
        let bytes = timeout(self.deadline, self.blobs.read_prefix(blob, size))
            .await
            .map_err(|_elapsed| timed_out())?
            .map_err(lost)?
            .unwrap_or_default();
        if bytes.len() != size || BlobDigest::of(&bytes) != blob.digest {
            return Err(damaged());
        }
        ResultFields::decode(&bytes).map_err(lost)
    }
}

fn value(value: &ResultValue) -> Result<FieldValue, agent::Error> {
    Ok(match value {
        ResultValue::Scalar(value) => scalar(value),
        ResultValue::List(items) => FieldValue::List(items.iter().map(scalar).collect()),
        ResultValue::Records(stored) => {
            let mut records = Records::new(stored.names.iter().map(|name| name.as_str()));
            for row in stored.rows.iter() {
                records.push(row.iter().map(scalar).collect())?;
            }
            FieldValue::Records(records)
        }
    })
}

fn scalar(value: &ResultScalar) -> FieldValue {
    match value {
        ResultScalar::Null => FieldValue::Null,
        ResultScalar::Bool(value) => FieldValue::Bool(*value),
        ResultScalar::Int(value) => FieldValue::Int(*value),
        ResultScalar::Text(text) => FieldValue::Text(text.as_str().to_owned()),
    }
}

fn damaged() -> agent::Error {
    agent::Error::new(
        agent::ErrorKind::Blobs,
        "the stored result of this call is damaged",
    )
}
