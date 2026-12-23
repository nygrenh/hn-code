#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use super::*;
use crate::MediaType;

fn text(value: &str) -> ResultScalar {
    ResultScalar::Text(BoundedText::new(value).unwrap())
}

fn field(name: &str, value: ResultValue) -> ResultField {
    ResultField {
        name: BoundedText::new(name).unwrap(),
        value,
    }
}

fn records(rows: Vec<Vec<ResultScalar>>) -> ResultValue {
    ResultValue::Records(ResultRecords {
        names: BoundedVec::new(vec![
            BoundedText::new("path").unwrap(),
            BoundedText::new("line").unwrap(),
        ])
        .unwrap(),
        rows: BoundedVec::new(
            rows.into_iter()
                .map(|row| BoundedVec::new(row).unwrap())
                .collect(),
        )
        .unwrap(),
    })
}

fn result(fields: ResultContent) -> ToolResult {
    ToolResult {
        truncated: false,
        reason: None,
        fields,
    }
}

#[test]
fn fields_are_sorted_and_survive_a_round_trip() {
    let fields = ResultFields::new(vec![
        field(
            "matches",
            records(vec![vec![text("a:b.rs"), ResultScalar::Int(-3)]]),
        ),
        field(
            "lines",
            ResultValue::List(BoundedVec::new(vec![ResultScalar::Int(i64::MAX)]).unwrap()),
        ),
        field("absent", ResultValue::Scalar(ResultScalar::Null)),
    ])
    .unwrap();
    let names: Vec<_> = fields.as_slice().iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["absent", "lines", "matches"]);
    let bytes = fields.encode().unwrap();
    assert_eq!(ResultFields::decode(&bytes).unwrap(), fields);
    result(ResultContent::Inline(fields))
        .check(CheckMode::Write)
        .unwrap();
}

#[test]
fn malformed_fields_are_refused_on_both_sides() {
    let null = || ResultValue::Scalar(ResultScalar::Null);
    let short = records(vec![vec![text("a")]]);
    for bad in [
        vec![field("a", null()), field("a", null())],
        vec![field("", null())],
        vec![field("rows", short)],
    ] {
        ResultFields::new(bad.clone()).unwrap_err();
        let bytes = serde_base::encode(&bad).unwrap();
        ResultFields::decode(&bytes).unwrap_err();
    }
    let unsorted = serde_base::encode(&vec![field("b", null()), field("a", null())]).unwrap();
    ResultFields::decode(&unsorted).unwrap_err();
    let mut long = ResultFields::default().encode().unwrap();
    long.push(0);
    ResultFields::decode(&long).unwrap_err();
    ResultFields::decode(&vec![0; MAX_RESULT_BYTES + 1]).unwrap_err();
}

#[test]
fn an_event_holds_small_fields_and_only_typed_blobs() {
    let large = ResultFields::new(vec![field(
        "text",
        ResultValue::Scalar(text(&"x".repeat(MAX_INLINE_RESULT_BYTES))),
    )])
    .unwrap();
    result(ResultContent::Inline(large))
        .check(CheckMode::Read)
        .unwrap_err();
    let blob = |media: &str, size| {
        result(ResultContent::Blob(BlobRef {
            digest: integrity_base::BlobDigest::from_bytes([1; 32]),
            size,
            media_type: MediaType::new(media).unwrap(),
        }))
    };
    blob(RESULT_MEDIA_TYPE, 9).check(CheckMode::Read).unwrap();
    for bad in [
        blob("text/plain", 9),
        blob(RESULT_MEDIA_TYPE, MAX_RESULT_BYTES as u64 + 1),
    ] {
        bad.check(CheckMode::Read).unwrap_err();
    }
    let mut empty = blob(RESULT_MEDIA_TYPE, 9);
    empty.reason = Some(BoundedText::default());
    empty.check(CheckMode::Write).unwrap_err();
}
