//! SSE framing through the public decoder.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions and fixtures"
)]
use hn_code_agent_http_base::{ErrorKind, MAX_SSE_EVENT_BYTES, SseDecoder};
use proptest::prelude::*;

const TRANSCRIPT: &str = ": OPENROUTER PROCESSING\n\nevent: message\ndata: {\"a\":1}\n\n: keep-alive\n\ndata: line one\ndata: line two\n\nid: 7\nretry: 10\ndata:no-space\n\ndata\n\ndata: [DONE]\n\n";

fn decode(chunks: &[&[u8]]) -> (Vec<String>, Option<ErrorKind>) {
    let mut decoder = SseDecoder::new();
    let mut events = Vec::new();
    for chunk in chunks {
        if let Err(error) = decoder.push(chunk) {
            return (events, Some(error.kind()));
        }
        loop {
            match decoder.next_event() {
                Ok(Some(data)) => events.push(data),
                Ok(None) => break,
                Err(error) => return (events, Some(error.kind())),
            }
        }
    }
    (events, None)
}

fn expected() -> Vec<String> {
    ["{\"a\":1}", "line one\nline two", "no-space", "", "[DONE]"]
        .map(str::to_owned)
        .to_vec()
}

#[test]
fn transcript_yields_data_and_skips_comments_and_other_fields() {
    assert_eq!(decode(&[TRANSCRIPT.as_bytes()]), (expected(), None));
}

#[test]
fn crlf_line_endings_parse_like_lf() {
    let crlf = TRANSCRIPT.replace('\n', "\r\n");
    assert_eq!(decode(&[crlf.as_bytes()]), (expected(), None));
}

#[test]
fn one_byte_at_a_time_parses_like_whole() {
    let bytes: Vec<&[u8]> = TRANSCRIPT.as_bytes().chunks(1).collect();
    assert_eq!(decode(&bytes), (expected(), None));
}

#[test]
fn comment_only_stream_yields_nothing() {
    assert_eq!(
        decode(&[b": OPENROUTER PROCESSING\n\n: OPENROUTER PROCESSING\n\n"]),
        (Vec::new(), None)
    );
}

#[test]
fn unterminated_last_event_is_dropped() {
    assert_eq!(
        decode(&[b"data: a\n\ndata: tail"]),
        (vec!["a".to_owned()], None)
    );
    assert_eq!(decode(&[b"data: a\n\ndata: tail\n"]).0, ["a"]);
}

#[test]
fn invalid_utf8_event_fails_and_later_events_remain_readable() {
    let mut decoder = SseDecoder::new();
    decoder.push(b"data: \xff\xfe\n\ndata: ok\n\n").unwrap();
    assert_eq!(
        decoder.next_event().unwrap_err().kind(),
        ErrorKind::InvalidUtf8
    );
    assert_eq!(decoder.next_event().unwrap().as_deref(), Some("ok"));
}

#[test]
fn oversized_chunk_is_rejected_without_poisoning_the_decoder() {
    let oversized = vec![b'x'; MAX_SSE_EVENT_BYTES + 1];
    let mut decoder = SseDecoder::new();
    assert_eq!(
        decoder.push(&oversized).unwrap_err().kind(),
        ErrorKind::EventTooLarge
    );
    decoder.push(b"data: ok\n\n").unwrap();
    assert_eq!(decoder.next_event().unwrap().as_deref(), Some("ok"));
}

#[test]
fn unbounded_event_is_rejected_before_buffering_more() {
    let chunk = vec![b'x'; 1024 * 1024];
    let count = MAX_SSE_EVENT_BYTES / chunk.len() + 1;
    let chunks: Vec<&[u8]> = std::iter::repeat_n(chunk.as_slice(), count).collect();
    assert_eq!(
        decode(&chunks),
        (Vec::new(), Some(ErrorKind::EventTooLarge))
    );
}

#[test]
fn oversized_multi_line_data_is_rejected() {
    let line = format!("data: {}\n", "x".repeat(1024 * 1024));
    let count = MAX_SSE_EVENT_BYTES / line.len() + 1;
    let chunks: Vec<&[u8]> = std::iter::repeat_n(line.as_bytes(), count).collect();
    assert_eq!(decode(&chunks).1, Some(ErrorKind::EventTooLarge));
}

#[test]
fn consumed_events_free_their_budget() {
    let event = format!("data: {}\n\n", "x".repeat(1024 * 1024));
    let mut decoder = SseDecoder::new();
    for _ in 0..(MAX_SSE_EVENT_BYTES / event.len() * 2) {
        decoder.push(event.as_bytes()).unwrap();
        assert!(decoder.next_event().unwrap().is_some());
    }
}

proptest! {
    #[test]
    fn arbitrary_splits_yield_the_same_events(
        crlf in any::<bool>(),
        splits in proptest::collection::vec(any::<prop::sample::Index>(), 0..8),
    ) {
        let text = if crlf { TRANSCRIPT.replace('\n', "\r\n") } else { TRANSCRIPT.to_owned() };
        let bytes = text.as_bytes();
        let mut cuts: Vec<usize> = splits.iter().map(|index| index.index(bytes.len() + 1)).collect();
        cuts.sort_unstable();
        let mut chunks = Vec::new();
        let mut rest = bytes;
        let mut start = 0;
        for cut in cuts {
            let (head, tail) = rest.split_at(cut - start);
            chunks.push(head);
            rest = tail;
            start = cut;
        }
        chunks.push(rest);
        prop_assert_eq!(decode(&chunks), (expected(), None));
    }

    #[test]
    fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..512)) {
        let _ = decode(&[&bytes]);
    }
}
