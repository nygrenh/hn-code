#![forbid(unsafe_code)]

use client_core::Client;
use codec_json::JsonCodec;
use id_base::Id;
use replica_sqlite::SqliteReplicaStore;
use secure_channel::{ClientConfig, ClientHandshake, SecureChannel};
use transport_client::ClientTransport;

error_base::define_error!(
    Error,
    ErrorKind,
    cli_err {
        Startup,
        Replica,
        Transport,
        Codec,
        Protocol,
        SecureChannel
    }
);

async fn run() -> Result<(), Error> {
    let session_id = std::env::var("TAU_SESSION_ID")
        .map_err(|error| cli_err!(Startup, "TAU_SESSION_ID is required", error,))?
        .parse::<Id>()
        .map_err(|error| cli_err!(Startup, "TAU_SESSION_ID is not a UUID", error,))?;
    let database_url =
        std::env::var("TAU_REPLICA_DATABASE").unwrap_or_else(|_| "sqlite::memory:".to_owned());
    let master_url =
        std::env::var("TAU_MASTER_URL").unwrap_or_else(|_| "ws://127.0.0.1:4321".to_owned());

    let store = SqliteReplicaStore::connect(&database_url)
        .await
        .map_err(|error| cli_err!(Replica, "failed to open the replica database", error,))?;
    let mut client = Client::load(store, session_id)
        .await
        .map_err(|error| cli_err!(Replica, "failed to load the client replica", error,))?;
    let mut transport = ClientTransport::connect(&master_url)
        .await
        .map_err(|error| cli_err!(Transport, "failed to connect to the master", error,))?;
    let mut handshake =
        ClientHandshake::new(ClientConfig::development().map_err(|error| {
            cli_err!(SecureChannel, "failed to configure secure channel", error,)
        })?)
        .map_err(|error| cli_err!(SecureChannel, "failed to initialize secure channel", error,))?;
    transport
        .send(
            handshake
                .start()
                .map_err(|error| {
                    cli_err!(SecureChannel, "failed to create client handshake", error,)
                })?
                .into(),
        )
        .await
        .map_err(|error| cli_err!(Transport, "failed to send client handshake", error,))?;
    let handshake_response = transport
        .recv()
        .await
        .map_err(|error| cli_err!(Transport, "failed to receive server handshake", error,))?
        .ok_or_else(|| cli_err!(SecureChannel, "master closed during handshake"))?;
    let final_handshake = handshake
        .receive(&handshake_response)
        .map_err(|error| cli_err!(SecureChannel, "server handshake was rejected", error,))?
        .ok_or_else(|| cli_err!(SecureChannel, "server sent an incomplete handshake"))?;
    transport
        .send(final_handshake.into())
        .await
        .map_err(|error| cli_err!(Transport, "failed to send final handshake", error,))?;
    let mut channel = handshake
        .finish()
        .map_err(|error| cli_err!(SecureChannel, "failed to establish secure channel", error,))?;
    let codec = JsonCodec::default();

    let resume = client.resume_frame(Id::new_v4());
    send_frame(&mut transport, &mut channel, &codec, &resume).await?;
    let frame = receive_frame(&mut transport, &mut channel, &codec).await?;
    if let protocol::Message::Sync(response) = frame.message {
        client
            .apply_sync(response)
            .await
            .map_err(|error| cli_err!(Protocol, "master sent an invalid sync response", error,))?;
    } else {
        return Err(cli_err!(Protocol, "master did not return a sync response"));
    }

    if let Ok(content) = std::env::var("TAU_MESSAGE") {
        let command = client.append_message_command(Id::new_v4(), content);
        send_frame(&mut transport, &mut channel, &codec, &command).await?;
        let frame = receive_frame(&mut transport, &mut channel, &codec).await?;
        if let protocol::Message::Event(event) = frame.message {
            client
                .apply_received_event(event)
                .await
                .map_err(|error| cli_err!(Protocol, "master sent an invalid event", error,))?;
        } else {
            return Err(cli_err!(
                Protocol,
                "master did not return an event response"
            ));
        }
    }

    println!(
        "connected to master for session {} ({} events)",
        client.session_id(),
        client.snapshot().event_count
    );
    transport
        .close()
        .await
        .map_err(|error| cli_err!(Transport, "failed to close the master connection", error,))
}

async fn send_frame(
    transport: &mut ClientTransport,
    channel: &mut SecureChannel,
    codec: &JsonCodec,
    frame: &protocol::Frame,
) -> Result<(), Error> {
    let bytes = codec
        .encode(frame)
        .map_err(|error| cli_err!(Codec, "failed to encode protocol frame", error,))?;
    let bytes = channel
        .encrypt(&bytes)
        .map_err(|error| cli_err!(SecureChannel, "failed to encrypt protocol frame", error,))?;
    transport
        .send(bytes.into())
        .await
        .map_err(|error| cli_err!(Transport, "failed to send protocol frame", error,))
}

async fn receive_frame(
    transport: &mut ClientTransport,
    channel: &mut SecureChannel,
    codec: &JsonCodec,
) -> Result<protocol::Frame, Error> {
    let bytes = transport
        .recv()
        .await
        .map_err(|error| cli_err!(Transport, "failed to receive protocol frame", error,))?
        .ok_or_else(|| cli_err!(Transport, "master closed the connection"))?;
    let bytes = channel
        .decrypt(&bytes)
        .map_err(|error| cli_err!(SecureChannel, "failed to decrypt protocol frame", error,))?;
    codec
        .decode_frame(&bytes)
        .map_err(|error| cli_err!(Codec, "failed to decode protocol frame", error,))
}

fn main() -> Result<(), Error> {
    let runtime = process_base::runtime_base::tokio::runtime::Runtime::new()
        .map_err(|error| cli_err!(Startup, "client runtime must start", error,))?;
    runtime.block_on(run())
}
