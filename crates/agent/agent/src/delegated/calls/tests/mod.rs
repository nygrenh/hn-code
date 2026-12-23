#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use super::*;

#[test]
fn a_prefix_covers_exactly_the_ids_that_start_with_it() {
    let id = ToolCallId::from_bytes([0x3f; 16]);
    let text = id.to_string();
    for digits in [4, 5, 8, 9, 14, 35, 36] {
        let prefix = CallIdPrefix::parse(text.get(..digits).unwrap()).unwrap();
        let (first, last) = prefix.range();
        assert!(first <= id && id <= last, "{digits}");
        assert!(first.to_string().starts_with(text.get(..digits).unwrap()));
        assert!(last.to_string().starts_with(text.get(..digits).unwrap()));
        assert_eq!(prefix.whole(), (digits == 36).then_some(id));
    }
    assert_eq!(CallIdPrefix::short(id), "3f3f3f3f");
}

#[test]
fn text_that_no_id_starts_with_is_refused() {
    let long = format!("{}0", ToolCallId::from_bytes([1; 16]));
    for text in [
        "",
        "3f3",
        "xyz12",
        "3f3f3f3f3",
        "3f3f-",
        "3é3f",
        long.as_str(),
    ] {
        let error = CallIdPrefix::parse(text).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidRequest, "{text}");
    }
}
