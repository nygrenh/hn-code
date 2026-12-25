//! Body bounds, cancellation, request errors and status classification over loopback.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assertions_on_result_states,
    reason = "test assertions and fixtures"
)]
use hn_code_agent_http_base::{
    Error, ErrorKind, HttpFailure, parse_retry_after,
    re_exports::CancellationToken,
    read_bounded_body,
    reqwest::{Client, Response, StatusCode, header::HeaderMap, header::HeaderValue},
    retry_after, until_cancelled,
};
use httpmock::{Method::GET, MockServer};
use std::{error::Error as StdError, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpSocket, TcpStream},
    task::JoinHandle,
    time::{Instant, timeout},
};

const FIXTURE_TIMEOUT: Duration = Duration::from_secs(5);

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Error>();
    assert_send_sync::<HttpFailure>();
    assert_send_sync::<hn_code_agent_http_base::SseDecoder>();
};

async fn get(url: &str) -> Response {
    timeout(FIXTURE_TIMEOUT, Client::new().get(url).send())
        .await
        .unwrap()
        .unwrap()
}

async fn mock_body(body: &str) -> MockServer {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/");
            then.status(200).body(body);
        })
        .await;
    server
}

// Serves one raw HTTP response, then keeps the socket open until `hold` ends.
async fn serve_raw(response: Vec<u8>, hold: Duration) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut socket, _) = timeout(FIXTURE_TIMEOUT, listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut buffer = [0_u8; 4096];
        let _read = timeout(FIXTURE_TIMEOUT, socket.read(&mut buffer)).await;
        if !response.is_empty() {
            let _written = socket.write_all(&response).await;
        }
        tokio::time::sleep(hold).await;
    });
    (url, task)
}

fn chunked(chunks: &[&[u8]], finish: bool) -> Vec<u8> {
    let mut response = b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n".to_vec();
    for chunk in chunks {
        response.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
        response.extend_from_slice(chunk);
        response.extend_from_slice(b"\r\n");
    }
    if finish {
        response.extend_from_slice(b"0\r\n\r\n");
    }
    response
}

#[tokio::test]
async fn body_within_the_limit_is_read_whole() {
    let server = mock_body("hello").await;
    let body = read_bounded_body(get(&server.url("/")).await, 5)
        .await
        .unwrap();
    assert_eq!(body, b"hello");
}

#[tokio::test]
async fn declared_length_over_the_limit_fails_before_reading() {
    let server = mock_body("hello!").await;
    let error = read_bounded_body(get(&server.url("/")).await, 5)
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::BodyTooLarge);
}

#[tokio::test]
async fn streamed_body_is_cut_off_at_the_limit() {
    let response = chunked(&[b"abc", b"def"], false);
    let (url, server) = serve_raw(response, FIXTURE_TIMEOUT).await;
    let read = read_bounded_body(get(&url).await, 5);
    // The server never ends the body, so only the bound can finish the read.
    let error = timeout(FIXTURE_TIMEOUT, read).await.unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::BodyTooLarge);
    server.abort();
}

#[tokio::test]
async fn streamed_body_at_the_limit_is_accepted() {
    let response = chunked(&[b"abc", b"de"], true);
    let (url, server) = serve_raw(response, Duration::ZERO).await;
    let body = read_bounded_body(get(&url).await, 5).await.unwrap();
    assert_eq!(body, b"abcde");
    timeout(FIXTURE_TIMEOUT, server).await.unwrap().unwrap();
}

#[tokio::test]
async fn body_cut_by_the_peer_is_a_transport_error_with_source() {
    let response = b"HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\nabc".to_vec();
    let (url, server) = serve_raw(response, Duration::ZERO).await;
    let response = get(&url).await;
    let error = timeout(FIXTURE_TIMEOUT, read_bounded_body(response, 64))
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Transport);
    assert!(error.source().is_some());
    timeout(FIXTURE_TIMEOUT, server).await.unwrap().unwrap();
}

/// An address that refuses connections, its port taken while the streams live.
async fn refusing_address() -> (std::net::SocketAddr, [TcpStream; 2]) {
    let peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let socket = TcpSocket::new_v4().unwrap();
    // Bound before connecting, so no other connect can share the port.
    socket.bind(([127, 0, 0, 1], 0).into()).unwrap();
    let connect = socket.connect(peer.local_addr().unwrap());
    let held = timeout(FIXTURE_TIMEOUT, connect).await.unwrap().unwrap();
    let accepted = timeout(FIXTURE_TIMEOUT, peer.accept())
        .await
        .unwrap()
        .unwrap();
    (held.local_addr().unwrap(), [held, accepted.0])
}

#[tokio::test]
async fn connection_refused_is_a_transport_error_with_source() {
    let (address, _held) = refusing_address().await;
    let url = format!("http://{address}/");
    let failure = timeout(FIXTURE_TIMEOUT, Client::new().get(url).send())
        .await
        .unwrap()
        .unwrap_err();
    let error = Error::from(failure);
    assert_eq!(error.kind(), ErrorKind::Transport);
    assert!(error.source().is_some());
}

#[tokio::test]
async fn cancellation_ends_a_stalled_request_promptly() {
    let (url, server) = serve_raw(Vec::new(), FIXTURE_TIMEOUT).await;
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        trigger.cancel();
    });
    let started = Instant::now();
    let send = Client::new().get(url).send();
    let error = timeout(FIXTURE_TIMEOUT, until_cancelled(&cancel, send))
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Cancelled);
    assert!(started.elapsed() < FIXTURE_TIMEOUT);
    timeout(FIXTURE_TIMEOUT, canceller).await.unwrap().unwrap();
    server.abort();
}

#[tokio::test]
async fn a_ready_future_wins_over_an_uncancelled_token() {
    let cancel = CancellationToken::new();
    assert_eq!(until_cancelled(&cancel, async { 7 }).await.unwrap(), 7);
}

#[test]
fn statuses_classify_into_failure_classes() {
    for (status, failure) in [
        (401, HttpFailure::Unauthorized),
        (402, HttpFailure::PaymentRequired),
        (403, HttpFailure::Forbidden),
        (408, HttpFailure::Timeout),
        (504, HttpFailure::Timeout),
        (413, HttpFailure::PayloadTooLarge),
        (429, HttpFailure::RateLimited),
        (400, HttpFailure::InvalidRequest),
        (404, HttpFailure::InvalidRequest),
        (422, HttpFailure::InvalidRequest),
        (500, HttpFailure::Unavailable),
        (502, HttpFailure::Unavailable),
        (503, HttpFailure::Unavailable),
        (200, HttpFailure::UnexpectedStatus),
        (204, HttpFailure::UnexpectedStatus),
        (307, HttpFailure::UnexpectedStatus),
        (101, HttpFailure::UnexpectedStatus),
    ] {
        let status = StatusCode::from_u16(status).unwrap();
        assert_eq!(HttpFailure::classify(status), failure, "status {status}");
    }
}

#[test]
fn retry_after_parses_seconds_and_ignores_dates() {
    assert_eq!(parse_retry_after(" 7 "), Some(Duration::from_secs(7)));
    assert_eq!(parse_retry_after("0"), Some(Duration::ZERO));
    assert_eq!(parse_retry_after("Wed, 21 Oct 2026 07:28:00 GMT"), None);
    assert_eq!(parse_retry_after("-1"), None);
    assert_eq!(parse_retry_after("1.5"), None);
    assert_eq!(parse_retry_after(""), None);
}

#[test]
fn retry_after_reads_the_header() {
    let mut headers = HeaderMap::new();
    assert_eq!(retry_after(&headers), None);
    headers.insert("retry-after", HeaderValue::from_static("12"));
    assert_eq!(retry_after(&headers), Some(Duration::from_secs(12)));
    headers.insert("retry-after", HeaderValue::from_bytes(b"\xff").unwrap());
    assert_eq!(retry_after(&headers), None);
}
