//! Auto-trait, Debug and text-handling contracts of the public API.
use hn_code_tui_inline::{
    Advance, Committer, Composer, CrosstermModes, InlineOptions, InlineTerminal, LiveFrame,
    LiveRegion, Row, StdoutBackend, TermSize, TerminalGuard, WrapWidth, sanitize, wrap,
};

const fn assert_send<T: Send>() {}
const fn assert_send_sync<T: Send + Sync>() {}

const _: () = {
    assert_send::<InlineTerminal<StdoutBackend>>();
    assert_send::<TerminalGuard<CrosstermModes>>();
    assert_send_sync::<Committer>();
    assert_send_sync::<hn_code_tui_inline::ApprovalPrompt>();
    assert_send_sync::<hn_code_tui_inline::ApprovalRequest>();
    assert_send_sync::<hn_code_tui_inline::PromptAction>();
    assert_send_sync::<hn_code_tui_inline::PromptKey>();
    assert_send_sync::<hn_code_tui_inline::BellPolicy>();
    assert_send_sync::<hn_code_tui_inline::Focus<'static>>();
    assert_send_sync::<Composer>();
    assert_send_sync::<LiveRegion>();
    assert_send_sync::<LiveFrame>();
    assert_send_sync::<Advance>();
    assert_send_sync::<Row>();
    assert_send_sync::<TermSize>();
    assert_send_sync::<hn_code_tui_inline::Error>();
};

#[test]
fn public_handles_have_useful_debug() {
    let vt = crate::common::Vt::new(5, 20);
    let terminal = InlineTerminal::new(vt, InlineOptions::new()).unwrap();
    for debug in [
        format!("{terminal:?}"),
        format!("{:?}", Committer::new()),
        format!("{:?}", LiveRegion::new()),
        format!("{:?}", StdoutBackend::new()),
        format!("{:?}", CrosstermModes::new()),
    ] {
        assert!(debug.len() > 8, "{debug}");
    }
}

#[test]
fn prompt_debug_hides_the_typed_deny_reason() {
    let action = hn_code_tui_inline::PromptAction::Deny {
        reason: "private words".to_owned(),
    };
    let debug = format!("{action:?}");
    assert!(!debug.contains("private"), "{debug}");
    let mut prompt = hn_code_tui_inline::ApprovalPrompt::new(
        hn_code_tui_inline::ApprovalRequest::new(&crate::common::approval(1)),
    );
    prompt.apply(hn_code_tui_inline::PromptKey::Key(
        hn_code_tui_inline::ComposerKey::Char('d'),
    ));
    prompt.apply(hn_code_tui_inline::PromptKey::Key(
        hn_code_tui_inline::ComposerKey::Paste("private words".to_owned()),
    ));
    let debug = format!("{prompt:?}");
    assert!(!debug.contains("private"), "{debug}");
}

#[test]
fn term_size_raises_zero_sides_to_one() {
    let size = TermSize::new(0, 0);
    assert_eq!((size.cols(), size.rows()), (1, 1));
}

#[test]
fn wrap_keeps_line_structure() {
    assert!(wrap("", WrapWidth::Columns(10)).is_empty());
    assert_eq!(wrap("\n", WrapWidth::Columns(10)), [""]);
    assert_eq!(wrap("a\n\nb\n", WrapWidth::Columns(10)), ["a", "", "b"]);
    assert_eq!(
        wrap("hello wonderful world", WrapWidth::Columns(10)),
        ["hello", "wonderful", "world"]
    );
    assert_eq!(
        wrap("abcdefghijkl", WrapWidth::Columns(5)),
        ["abcde", "fghij", "kl"]
    );
    assert_eq!(
        wrap("no wrapping at all here", WrapWidth::Unbounded),
        ["no wrapping at all here"]
    );
}

#[test]
fn sanitize_drops_controls_and_bidi_overrides() {
    assert_eq!(
        sanitize("a\x1b[1mb\u{9b}c\u{202e}d\u{2066}e\tf\r\n"),
        "a[1mbcde    f\n"
    );
}
