//! Turn input bounds.
use crate::prelude::*;

use std::io::Cursor;

#[test]
fn stdin_message_accepts_the_limit_but_rejects_more() {
    let accepted = vec![b'x'; 1024 * 1024];
    assert_eq!(
        crate::commands::turns::read_message(Cursor::new(accepted))
            .unwrap()
            .len(),
        1024 * 1024
    );

    let rejected = vec![b'x'; 1024 * 1024 + 1];
    let error = crate::commands::turns::read_message(Cursor::new(rejected)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Usage);
    assert!(error.message().contains("too large"));
}
