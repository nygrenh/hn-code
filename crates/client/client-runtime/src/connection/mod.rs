//! One connection task: WebSocket, Noise XX with the pinned key, then a reader
//! and a writer of secure-channel frames. It carries opaque plaintext frames;
//! the state owner encodes and decodes them.
use crate::prelude::*;

use std::time::{Duration, Instant};

use client_state::{ConnectionId, TransportEvent};
use id_base::MasterId;
use protocol::StaticPub;
use runtime_base::CancellationToken;
use secure_channel::{ClientHandshake, RecvHalf, SendHalf};
use tokio::sync::mpsc;
use transport_client::{ClientReader, ClientTransport, ClientWriter, RawMessage};

use crate::owner::{ConnectionFailure, Internal};

/// How long one idle receive waits before checking again; liveness is client-state's.
const IDLE_RECEIVE: Duration = Duration::from_secs(3600);

/// What a connection task reports to the state owner, in order.
#[derive(Debug)]
pub(crate) enum ConnEvent {
    Transport(TransportEvent),
    Handshake(StaticPub),
    /// The peer is not the pinned master; no device key was revealed to it.
    WrongKey,
    Plaintext(Vec<u8>),
}

/// One encoded frame for the writer.
#[derive(Debug)]
pub(crate) enum Outbound {
    Frame(Vec<u8>),
    /// The last frame: after it, the writer waits for the master to close.
    Goodbye(Vec<u8>),
}

/// Everything one attempt needs.
#[derive(Debug)]
pub(crate) struct ConnectionPlan {
    pub(crate) master: MasterId,
    pub(crate) conn: ConnectionId,
    pub(crate) endpoints: Vec<String>,
    pub(crate) channel: secure_channel::ClientConfig,
    pub(crate) io_timeout: Duration,
    pub(crate) handshake_timeout: Duration,
}

/// Why a handshake failed.
enum HandshakeFault {
    /// The peer is not the pinned master.
    WrongKey,
    Other,
}

/// Why a connection ended.
enum End {
    Closed,
    Failed,
}

struct Reporter {
    master: MasterId,
    conn: ConnectionId,
    inputs: mpsc::Sender<Internal>,
    failures: mpsc::UnboundedSender<ConnectionFailure>,
}

impl Reporter {
    /// Hands one event to the state owner, waiting for room. `false` once it is gone.
    async fn report(&self, event: ConnEvent) -> bool {
        self.inputs
            .send(Internal::Conn {
                master: self.master,
                conn: self.conn,
                event,
            })
            .await
            .is_ok()
    }

    /// Reports a failure while unwinding or being aborted.
    ///
    /// This uses a separate unbounded terminal-failure channel because the normal
    /// input queue may be full while the owner is draining earlier events.
    fn try_report_failure(&self) {
        let _ignored = self.failures.send(ConnectionFailure {
            master: self.master,
            conn: self.conn,
        });
    }
}

/// Ensures an abnormal task exit reaches the state owner with its connection id.
struct FailureGuard<'a> {
    reporter: &'a Reporter,
    armed: bool,
}

impl<'a> FailureGuard<'a> {
    fn new(reporter: &'a Reporter) -> Self {
        Self {
            reporter,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for FailureGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.reporter.try_report_failure();
        }
    }
}

/// Runs one connection until it ends, the owner drops `frames`, or `token` fires.
///
/// Always reports a final `Closed` or `Failed` unless the owner is gone. Never
/// fails: every I/O and channel error ends the connection.
pub(crate) async fn run(
    plan: ConnectionPlan,
    frames: mpsc::Receiver<Outbound>,
    inputs: mpsc::Sender<Internal>,
    failures: mpsc::UnboundedSender<ConnectionFailure>,
    token: CancellationToken,
) -> Result<(), Error> {
    let reporter = Reporter {
        master: plan.master,
        conn: plan.conn,
        inputs,
        failures,
    };
    let mut failure_guard = FailureGuard::new(&reporter);
    let end = tokio::select! {
        () = token.cancelled() => End::Closed,
        end = drive(plan, frames, &reporter) => end,
    };
    let event = match end {
        End::Closed => TransportEvent::Closed,
        End::Failed => TransportEvent::Failed,
    };
    report_end(&reporter, &mut failure_guard, event).await;
    Ok(())
}

async fn report_end(
    reporter: &Reporter,
    failure_guard: &mut FailureGuard<'_>,
    event: TransportEvent,
) {
    // Only disarm after delivery. If cancellation aborts this await because the
    // bounded queue is full, the guard's terminal event still reaches the owner.
    if reporter.report(ConnEvent::Transport(event)).await {
        failure_guard.disarm();
    }
}

async fn drive(plan: ConnectionPlan, frames: mpsc::Receiver<Outbound>, reporter: &Reporter) -> End {
    let Some(mut transport) = open(&plan.endpoints, plan.io_timeout).await else {
        return End::Failed;
    };
    if !reporter
        .report(ConnEvent::Transport(TransportEvent::Connected))
        .await
    {
        return End::Closed;
    }
    let deadline = Instant::now() + plan.handshake_timeout;
    let channel = match handshake(&mut transport, plan.channel, deadline).await {
        Ok(channel) => channel,
        Err(HandshakeFault::WrongKey) => {
            reporter.report(ConnEvent::WrongKey).await;
            return End::Failed;
        }
        Err(HandshakeFault::Other) => return End::Failed,
    };
    let peer = StaticPub::from_bytes(*channel.peer_key().as_bytes());
    if !reporter.report(ConnEvent::Handshake(peer)).await {
        return End::Closed;
    }
    let (mut send, mut recv) = channel.into_halves();
    let (mut reader, mut writer) = transport.into_split();
    let reading = read(&mut reader, &mut recv, reporter);
    tokio::pin!(reading);
    let written = tokio::select! {
        end = &mut reading => return end,
        written = write(&mut writer, &mut send, frames, plan.io_timeout) => written,
    };
    match written {
        Written::Failed => return End::Failed,
        // The master closes after Goodbye; reading until then keeps the Goodbye from
        // being lost to a reset of unread data.
        Written::Goodbye => {
            let until = tokio::time::Instant::now() + plan.io_timeout;
            let _peer_closed = tokio::time::timeout_at(until, reading).await.is_ok();
        }
        Written::Drained => {}
    }
    send.close();
    match writer.close_until(Instant::now() + plan.io_timeout).await {
        Ok(()) => End::Closed,
        Err(_) => End::Failed,
    }
}

/// Tries each endpoint in order.
async fn open(endpoints: &[String], io_timeout: Duration) -> Option<ClientTransport> {
    for endpoint in endpoints {
        let deadline = Instant::now() + io_timeout;
        if let Ok(transport) = ClientTransport::connect_until(endpoint, deadline).await {
            return Some(transport);
        }
    }
    None
}

/// The three XX messages; the pin is checked before this device's key is sent.
async fn handshake(
    transport: &mut ClientTransport,
    config: secure_channel::ClientConfig,
    deadline: Instant,
) -> Result<secure_channel::SecureChannel, HandshakeFault> {
    let mut handshake = ClientHandshake::new(config).map_err(|_error| HandshakeFault::Other)?;
    let first = handshake.start().map_err(|_error| HandshakeFault::Other)?;
    transport
        .send_until(RawMessage::from_vec(first), deadline)
        .await
        .map_err(|_error| HandshakeFault::Other)?;
    let second = match transport.recv_until(deadline).await {
        Ok(Some(message)) => message,
        Ok(None) | Err(_) => return Err(HandshakeFault::Other),
    };
    let third = handshake
        .receive(second.as_bytes())
        .map_err(|error| match error.kind() {
            secure_channel::ErrorKind::PrologueMismatch
            | secure_channel::ErrorKind::PeerKeyMismatch => HandshakeFault::WrongKey,
            _ => HandshakeFault::Other,
        })?;
    transport
        .send_until(RawMessage::from_vec(third), deadline)
        .await
        .map_err(|_error| HandshakeFault::Other)?;
    handshake.finish().map_err(|_error| HandshakeFault::Other)
}

async fn read(reader: &mut ClientReader, recv: &mut RecvHalf, reporter: &Reporter) -> End {
    loop {
        let message = match reader.recv_until(Instant::now() + IDLE_RECEIVE).await {
            Ok(Some(message)) => message,
            Ok(None) => return End::Closed,
            Err(error) if error.kind() == transport_client::ErrorKind::Timeout => continue,
            Err(_) => return End::Failed,
        };
        let Ok(plaintext) = recv.decrypt(message.as_bytes()) else {
            return End::Failed;
        };
        if !reporter.report(ConnEvent::Plaintext(plaintext)).await {
            return End::Closed;
        }
    }
}

/// How the writer stopped.
enum Written {
    /// The owner dropped the queue.
    Drained,
    /// A Goodbye went out; the peer closes next.
    Goodbye,
    Failed,
}

/// Sends queued frames in order until the queue ends or a Goodbye is sent.
async fn write(
    writer: &mut ClientWriter,
    send: &mut SendHalf,
    mut frames: mpsc::Receiver<Outbound>,
    io_timeout: Duration,
) -> Written {
    while let Some(outbound) = frames.recv().await {
        let (plaintext, last) = match outbound {
            Outbound::Frame(plaintext) => (plaintext, false),
            Outbound::Goodbye(plaintext) => (plaintext, true),
        };
        let Ok(frame) = send.encrypt(&plaintext) else {
            return Written::Failed;
        };
        let deadline = Instant::now() + io_timeout;
        if writer
            .send_until(RawMessage::from_vec(frame), deadline)
            .await
            .is_err()
        {
            return Written::Failed;
        }
        if last {
            return Written::Goodbye;
        }
    }
    Written::Drained
}

#[cfg(test)]
mod tests {
    use super::*;

    use client_state::view::MasterSpec;
    use client_state::{ClientConfig, ClientState, Effect, Input, OsEntropy};

    fn identity() -> (MasterId, ConnectionId) {
        let master = MasterId::from_static_pub(&[7; 32]);
        let mut state = ClientState::new(ClientConfig::default(), Box::new(OsEntropy));
        let effects = state.handle(
            Instant::now(),
            Input::AddMaster(MasterSpec {
                id: master,
                label: String::from("test"),
                endpoints: vec![String::from("ws://127.0.0.1:1")],
                auto_connect: true,
                ticket: None,
                state: client_state::MasterState::Active,
            }),
        );
        let conn = effects
            .into_iter()
            .find_map(|effect| match effect {
                Effect::Connect { conn, .. } => Some(conn),
                _ => None,
            })
            .expect("auto-connect opens a connection");
        (master, conn)
    }

    #[tokio::test]
    async fn terminal_report_guard_bypasses_full_input_queue_when_dropped() {
        let (master, conn) = identity();
        let (inputs, mut received) = mpsc::channel(1);
        let (failures, mut terminal_failures) = mpsc::unbounded_channel();
        inputs
            .send(Internal::Conn {
                master,
                conn,
                event: ConnEvent::Transport(TransportEvent::Connected),
            })
            .await
            .expect("the normal queue accepts its first event");
        let reporter = Reporter {
            master,
            conn,
            inputs,
            failures,
        };
        let mut guard = FailureGuard::new(&reporter);
        {
            let report = report_end(&reporter, &mut guard, TransportEvent::Closed);
            tokio::pin!(report);
            let pending = std::future::poll_fn(|context| match report.as_mut().poll(context) {
                std::task::Poll::Pending => std::task::Poll::Ready(true),
                std::task::Poll::Ready(()) => std::task::Poll::Ready(false),
            })
            .await;
            assert!(
                pending,
                "the full normal queue keeps the terminal report pending"
            );
        }
        // Aborting the terminal report at this point drops the guard, which must
        // not use try_send on the already-full normal queue.
        drop(guard);

        let failure = terminal_failures
            .recv()
            .await
            .expect("aborting cannot drop the terminal failure");
        assert_eq!(failure.master, master);
        assert_eq!(failure.conn, conn);
        assert!(received.try_recv().is_ok(), "the normal queue stayed full");
    }
}
