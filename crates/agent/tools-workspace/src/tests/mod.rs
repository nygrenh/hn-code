use crate::prelude::*;

#[test]
fn error_macro_preserves_kind_and_message() {
    let error = tools_workspace_err!(InvalidArguments, "path is required");
    assert_eq!(error.kind(), ErrorKind::InvalidArguments);
    assert_eq!(error.to_string(), "path is required");
}
