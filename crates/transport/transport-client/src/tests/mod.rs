use crate::prelude::*;
use std::time::{Duration, Instant};

use crate::support::is_tls_url;
use transport_server::{CloseCause as ServerCause, ServerConnection, ServerTransport};

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

async fn pair_with(config: TransportConfig) -> (ClientTransport, ServerConnection) {
    let server = ServerTransport::bind("127.0.0.1:0").await.expect("bind");
    let address = server.local_addr().expect("local address");
    let url = format!("ws://{address}");
    let (client, connection) = tokio::join!(
        ClientTransport::connect_with_config_until(&url, config, deadline()),
        server.accept_until(deadline()),
    );
    (client.expect("connect"), connection.expect("accept"))
}

async fn pair() -> (ClientTransport, ServerConnection) {
    pair_with(TransportConfig::default()).await
}

#[test]
fn identifies_tls_urls_only_by_the_tls_scheme() {
    assert!(is_tls_url("wss://example.test/socket"));
    assert!(is_tls_url("WSS://example.test/socket"));
    assert!(!is_tls_url("ws://example.test/socket"));
}

/// An address that refuses connections, its port taken while the streams live.
async fn refusing_address() -> (std::net::SocketAddr, [tokio::net::TcpStream; 2]) {
    let peer = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("loopback");
    let socket = tokio::net::TcpSocket::new_v4().expect("loopback");
    // Bound before connecting, so no other connect can share the port.
    socket.bind(([127, 0, 0, 1], 0).into()).expect("loopback");
    let connect = socket.connect(peer.local_addr().expect("loopback"));
    let held = tokio::time::timeout(Duration::from_secs(5), connect)
        .await
        .expect("deadline")
        .expect("loopback");
    let accepted = tokio::time::timeout(Duration::from_secs(5), peer.accept())
        .await
        .expect("deadline")
        .expect("loopback");
    (held.local_addr().expect("loopback"), [held, accepted.0])
}

#[tokio::test]
async fn connect_to_a_closed_port_fails_with_connect_error() {
    let (address, _held) = refusing_address().await;
    let error = ClientTransport::connect_until(&format!("ws://{address}"), deadline())
        .await
        .unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::Connect));
}

#[tokio::test]
async fn connect_deadline_expiry_returns_timeout() {
    // Listener that never completes the WebSocket handshake.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("address");
    let error = ClientTransport::connect_until(
        &format!("ws://{address}"),
        Instant::now() + Duration::from_millis(100),
    )
    .await
    .unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::Timeout));
}

#[tokio::test]
async fn oversize_inbound_message_closes_the_client_with_a_typed_error() {
    let small = TransportConfig::new(1).expect("config");
    let server = ServerTransport::bind_with_limits("127.0.0.1:0", TransportConfig::default(), 4)
        .await
        .expect("bind");
    let address = server.local_addr().expect("address");
    let url = format!("ws://{address}");
    let (client, connection) = tokio::join!(
        ClientTransport::connect_with_config_until(&url, small, deadline()),
        server.accept_until(deadline()),
    );
    let (mut client, mut connection) = (client.expect("connect"), connection.expect("accept"));
    connection
        .send_until(RawMessage::from_vec(vec![0; 2]), deadline())
        .await
        .expect("server send");
    let error = client.recv_until(deadline()).await.unwrap_err();
    assert!(matches!(
        error.kind(),
        ErrorKind::MessageTooLarge { max: 1, .. }
    ));
    assert_eq!(client.cause(), Some(CloseCause::Failed));
}

#[tokio::test]
async fn oversize_send_is_rejected_locally_and_a_smaller_retry_works() {
    let config = TransportConfig::new(1).expect("config");
    let (mut client, mut server) = pair_with(config).await;
    let error = client
        .send_until(RawMessage::from_vec(vec![0; 2]), deadline())
        .await
        .unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::MessageTooLarge { .. }));
    assert!(!client.is_closed());
    client
        .send_until(RawMessage::from_vec(vec![1]), deadline())
        .await
        .expect("retry");
    assert_eq!(
        server.recv_until(deadline()).await.unwrap().unwrap(),
        RawMessage::from_vec(vec![1])
    );
}

#[tokio::test]
async fn receive_timeout_is_not_terminal_and_the_next_receive_works() {
    let (mut client, mut server) = pair().await;
    let error = client
        .recv_until(Instant::now() + Duration::from_millis(50))
        .await
        .unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::Timeout));
    assert!(!client.is_closed());
    server
        .send_until(RawMessage::from_vec(vec![4]), deadline())
        .await
        .expect("send");
    assert_eq!(
        client.recv_until(deadline()).await.unwrap().unwrap(),
        RawMessage::from_vec(vec![4])
    );
}

#[tokio::test]
async fn dropped_receive_future_does_not_close_the_connection() {
    let (mut client, mut server) = pair().await;
    {
        let receive = client.recv_until(deadline());
        tokio::pin!(receive);
        tokio::select! {
            _ = &mut receive => panic!("receive completed unexpectedly"),
            () = tokio::time::sleep(Duration::from_millis(20)) => {}
        }
    }
    assert!(!client.is_closed());
    server
        .send_until(RawMessage::from_vec(vec![4, 5, 6]), deadline())
        .await
        .expect("send");
    assert_eq!(
        client.recv_until(deadline()).await.unwrap().unwrap(),
        RawMessage::from_vec(vec![4, 5, 6])
    );
}

#[tokio::test]
async fn peer_close_is_observed_by_both_halves() {
    let (client, mut server) = pair().await;
    let (mut reader, mut writer) = client.into_split();
    server.close_until(deadline()).await.expect("server close");
    assert_eq!(server.cause(), Some(ServerCause::LocalClosed));
    assert!(reader.recv_until(deadline()).await.unwrap().is_none());
    assert_eq!(reader.cause(), Some(CloseCause::PeerClosed));
    assert_eq!(writer.cause(), Some(CloseCause::PeerClosed));
    assert!(matches!(
        writer
            .send_until(RawMessage::from_vec(vec![1]), deadline())
            .await,
        Err(error) if matches!(error.kind(), ErrorKind::Closed)
    ));
}

#[tokio::test]
async fn local_close_is_idempotent_and_the_server_sees_peer_close() {
    let (mut client, mut server) = pair().await;
    client.close_until(deadline()).await.expect("close");
    client.close_until(deadline()).await.expect("second close");
    assert_eq!(client.cause(), Some(CloseCause::LocalClosed));
    assert!(server.recv_until(deadline()).await.unwrap().is_none());
    assert_eq!(server.cause(), Some(ServerCause::PeerClosed));
    assert!(matches!(
        client.recv_until(deadline()).await,
        Err(error) if matches!(error.kind(), ErrorKind::Closed)
    ));
}

#[tokio::test]
async fn split_halves_work_from_separate_tasks() {
    let (client, mut server) = pair().await;
    let (mut reader, mut writer) = client.into_split();
    let read = tokio::spawn(async move { reader.recv_until(deadline()).await });
    let write = tokio::spawn(async move {
        writer
            .send_until(RawMessage::from_vec(vec![5]), deadline())
            .await
    });
    server
        .send_until(RawMessage::from_vec(vec![6]), deadline())
        .await
        .expect("server send");
    assert_eq!(
        read.await.expect("join").unwrap().unwrap(),
        RawMessage::from_vec(vec![6])
    );
    write.await.expect("join").expect("send");
    assert_eq!(
        server.recv_until(deadline()).await.unwrap().unwrap(),
        RawMessage::from_vec(vec![5])
    );
}

#[test]
fn public_transport_types_are_send_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ClientTransport>();
    assert_send_sync::<ClientReader>();
    assert_send_sync::<ClientWriter>();
    assert_send_sync::<Error>();
}
