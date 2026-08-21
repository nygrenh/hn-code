use crate::prelude::*;

use proptest::prelude::*;

// Mirrors the private bounds in `tool/mod.rs`; kept in sync manually since
// the constants are not part of the crate's public surface.
const MAX_TOOL_CALL_ID_BYTES: usize = 128;
const MAX_TOOL_RESULT_BYTES: usize = 64 * 1024;

proptest! {
    /// Any ASCII string within the byte bound is accepted and round-trips
    /// through `as_str()`/`Display` unchanged.
    #[test]
    fn tool_call_id_within_bound_round_trips(id in "[ -~]{1,128}") {
        prop_assert!(id.len() <= MAX_TOOL_CALL_ID_BYTES);
        let tool_call_id = ToolCallId::try_new(id.clone()).unwrap();
        prop_assert_eq!(tool_call_id.as_str(), id.as_str());
        prop_assert_eq!(tool_call_id.to_string(), id);
    }

    /// Any string exceeding the byte bound is rejected.
    #[test]
    fn tool_call_id_over_bound_is_rejected(id in "[ -~]{129,400}") {
        prop_assert!(id.len() > MAX_TOOL_CALL_ID_BYTES);
        let error = ToolCallId::try_new(id).unwrap_err();
        prop_assert_eq!(error.kind(), ErrorKind::InvalidResponse);
    }

    /// A tool result's content is accepted up to the byte bound and its
    /// text is preserved unchanged.
    #[test]
    fn tool_result_content_within_bound_round_trips(content in ".{0,256}") {
        let result = ToolResult::try_new("call-1", content.clone()).unwrap();
        prop_assert_eq!(result.content(), content.as_str());
    }

    /// Oversized tool result content is rejected by both constructors, and
    /// `try_new_or_recover` returns the content back to the caller instead
    /// of dropping it.
    #[test]
    fn tool_result_content_over_bound_is_rejected_and_recoverable(
        extra in 1_usize..256,
    ) {
        let content = "x".repeat(MAX_TOOL_RESULT_BYTES + extra);
        let error = ToolResult::try_new("call-1", content.clone()).unwrap_err();
        prop_assert_eq!(error.kind(), ErrorKind::InvalidRequest);

        let (recovered, error) = ToolResult::try_new_or_recover("call-1", content.clone())
            .unwrap_err();
        prop_assert_eq!(error.kind(), ErrorKind::InvalidRequest);
        prop_assert_eq!(recovered, content);
    }
}
