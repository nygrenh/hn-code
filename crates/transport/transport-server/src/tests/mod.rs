use crate::prelude::*;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};

type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn short_deadline() -> Instant {
    Instant::now() + Duration::from_millis(100)
}

/// Binds on loopback and returns a connected raw client plus the server side.
async fn pair(server: &ServerTransport) -> (Client, ServerConnection) {
    let address = server.local_addr().expect("local address");
    let (client, connection) = tokio::join!(
        connect_async(format!("ws://{address}")),
        server.accept_until(deadline()),
    );
    (
        client.expect("client connect").0,
        connection.expect("accept"),
    )
}

async fn bind() -> ServerTransport {
    ServerTransport::bind("127.0.0.1:0").await.expect("bind")
}

#[tokio::test]
async fn zero_connection_limit_is_rejected_before_binding() {
    for max_connections in [0, usize::MAX] {
        let error = ServerTransport::bind_with_limits(
            "127.0.0.1:0",
            TransportConfig::default(),
            max_connections,
        )
        .await
        .expect_err("invalid connection limit must be rejected");
        assert!(matches!(error.kind(), ErrorKind::Accept));
    }
}

#[tokio::test]
async fn message_of_65_540_bytes_closes_the_connection_with_a_typed_error() {
    let server = bind().await;
    let (mut client, mut connection) = pair(&server).await;
    client
        .send(Message::Binary(vec![0; MAX_MESSAGE_SIZE + 1].into()))
        .await
        .expect("client send");
    let error = connection
        .recv_until(deadline())
        .await
        .expect_err("oversize must fail");
    assert!(matches!(
        error.kind(),
        ErrorKind::MessageTooLarge { max: 65_539, .. }
    ));
    assert_eq!(connection.cause(), Some(CloseCause::Failed));
    assert!(matches!(
        connection.recv_until(deadline()).await,
        Err(error) if matches!(error.kind(), ErrorKind::Closed)
    ));
}

#[tokio::test]
async fn message_of_exactly_the_maximum_is_delivered() {
    let server = bind().await;
    let (mut client, mut connection) = pair(&server).await;
    client
        .send(Message::Binary(vec![7; MAX_MESSAGE_SIZE].into()))
        .await
        .expect("client send");
    let message = connection
        .recv_until(deadline())
        .await
        .expect("recv")
        .expect("payload");
    assert_eq!(message.len(), MAX_MESSAGE_SIZE);
    assert!(!connection.is_closed());
}

#[tokio::test]
async fn text_message_closes_the_connection_with_a_receive_error() {
    let server = bind().await;
    let (mut client, mut connection) = pair(&server).await;
    client
        .send(Message::text("hello"))
        .await
        .expect("client send");
    let error = connection.recv_until(deadline()).await.unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::Receive));
    assert_eq!(connection.cause(), Some(CloseCause::Failed));
}

#[tokio::test]
async fn oversize_send_is_rejected_locally_and_keeps_the_connection_open() {
    let server = bind().await;
    let (mut client, mut connection) = pair(&server).await;
    let error = connection
        .send_until(
            RawMessage::from_vec(vec![0; MAX_MESSAGE_SIZE + 1]),
            deadline(),
        )
        .await
        .unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::MessageTooLarge { .. }));
    assert!(!connection.is_closed());
    connection
        .send_until(RawMessage::from_vec(vec![1]), deadline())
        .await
        .expect("smaller retry");
    let Some(Ok(Message::Binary(payload))) = client.next().await else {
        panic!("expected binary message");
    };
    assert_eq!(payload.as_ref(), &[1]);
}

#[tokio::test]
async fn receive_timeout_is_not_terminal_and_the_next_receive_works() {
    let server = bind().await;
    let (mut client, mut connection) = pair(&server).await;
    let error = connection.recv_until(short_deadline()).await.unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::Timeout));
    assert!(!connection.is_closed());
    client
        .send(Message::Binary(vec![9].into()))
        .await
        .expect("client send");
    let message = connection.recv_until(deadline()).await.unwrap().unwrap();
    assert_eq!(message, RawMessage::from_vec(vec![9]));
}

#[tokio::test]
async fn dropped_receive_future_does_not_close_the_connection() {
    let server = bind().await;
    let (mut client, connection) = pair(&server).await;
    let (mut reader, writer) = connection.into_split();
    for _ in 0..3 {
        let recv = reader.recv_until(deadline());
        tokio::pin!(recv);
        tokio::select! {
            _ = &mut recv => panic!("recv completed unexpectedly"),
            () = tokio::time::sleep(Duration::from_millis(5)) => {}
        }
    }
    assert!(!reader.is_closed() && !writer.is_closed());
    client
        .send(Message::Binary(vec![3].into()))
        .await
        .expect("client send");
    assert_eq!(
        reader.recv_until(deadline()).await.unwrap().unwrap(),
        RawMessage::from_vec(vec![3])
    );
}

#[tokio::test]
async fn peer_close_is_observed_by_both_halves() {
    let server = bind().await;
    let (mut client, connection) = pair(&server).await;
    let (mut reader, mut writer) = connection.into_split();
    client.close(None).await.expect("client close");
    assert!(reader.recv_until(deadline()).await.unwrap().is_none());
    assert_eq!(reader.cause(), Some(CloseCause::PeerClosed));
    assert_eq!(writer.cause(), Some(CloseCause::PeerClosed));
    assert!(matches!(
        writer
            .send_until(RawMessage::from_vec(vec![1]), deadline())
            .await,
        Err(error) if matches!(error.kind(), ErrorKind::Closed)
    ));
    writer
        .close_until(deadline())
        .await
        .expect("close after peer close is idempotent");
    assert_eq!(writer.cause(), Some(CloseCause::PeerClosed));
}

#[tokio::test]
async fn local_close_is_recorded_for_both_halves_and_is_idempotent() {
    let server = bind().await;
    let (mut client, connection) = pair(&server).await;
    let (mut reader, mut writer) = connection.into_split();
    writer.close_until(deadline()).await.expect("local close");
    assert_eq!(reader.cause(), Some(CloseCause::LocalClosed));
    writer.close_until(deadline()).await.expect("second close");
    assert!(matches!(
        reader.recv_until(deadline()).await,
        Err(error) if matches!(error.kind(), ErrorKind::Closed)
    ));
    assert!(matches!(
        client.next().await,
        Some(Ok(Message::Close(_))) | None | Some(Err(_))
    ));
}

#[tokio::test]
async fn split_halves_work_from_separate_tasks() {
    let server = bind().await;
    let (mut client, connection) = pair(&server).await;
    let (mut reader, mut writer) = connection.into_split();
    let read = tokio::spawn(async move { reader.recv_until(deadline()).await });
    let write = tokio::spawn(async move {
        writer
            .send_until(RawMessage::from_vec(vec![5]), deadline())
            .await
    });
    client
        .send(Message::Binary(vec![6].into()))
        .await
        .expect("client send");
    let received = read.await.expect("join reader").unwrap().unwrap();
    write.await.expect("join writer").expect("send");
    assert_eq!(received, RawMessage::from_vec(vec![6]));
    let Some(Ok(Message::Binary(payload))) = client.next().await else {
        panic!("expected binary message");
    };
    assert_eq!(payload.as_ref(), &[5]);
}

// Each connect runs with its accept since the handshake needs the server to read.
#[tokio::test]
async fn accept_backs_off_at_the_connection_cap_and_resumes_after_a_drop() {
    let server = ServerTransport::bind_with_limits("127.0.0.1:0", TransportConfig::default(), 1)
        .await
        .expect("bind");
    let address = server.local_addr().expect("local address");
    let (first_client, first) = pair(&server).await;
    assert_eq!(server.available_connections(), 0);

    let third = tokio::spawn(async move { connect_async(format!("ws://{address}")).await });
    let error = server.accept_until(short_deadline()).await.unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::Timeout));
    assert!(!third.is_finished(), "handshake must wait at the cap");

    drop(first);
    drop(first_client);
    let second = server
        .accept_until(deadline())
        .await
        .expect("accept resumes once a permit frees");
    let client = third.await.expect("join").expect("client connect");
    assert!(!second.is_closed());
    drop(client);
}

#[tokio::test]
async fn permit_is_held_until_both_halves_are_dropped() {
    let server = ServerTransport::bind_with_limits("127.0.0.1:0", TransportConfig::default(), 1)
        .await
        .expect("bind");
    let (_client, connection) = pair(&server).await;
    let (reader, writer) = connection.into_split();
    drop(reader);
    assert_eq!(server.available_connections(), 0);
    drop(writer);
    assert_eq!(server.available_connections(), 1);
}

#[test]
fn public_transport_types_are_send_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ServerTransport>();
    assert_send_sync::<ServerConnection>();
    assert_send_sync::<ServerConnectionReader>();
    assert_send_sync::<ServerConnectionWriter>();
    assert_send_sync::<Error>();
}
