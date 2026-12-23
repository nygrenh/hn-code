//! A raw protocol client over real transport and secure channel, for frame-level tests.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use crypto::{NoiseKeyPair, StaticPublicKey};
use id_base::{InviteId, MasterId};
use protocol::{
    Body, BootstrapExt, ClientBody, ClientInfo, Codec, CodecName, Corr, DecodeContext, Decoded,
    DeviceKind, Direction, FrameFlags, FrameHeader, FrameHeaderParts, Hello, MAX_BODY, Pair,
    PairingCode, ProtocolRange, Reject, ServerBody, SubId, Welcome, WireCodec, WireError,
};
use secure_channel::{ClientConfig, ClientHandshake, RecvHalf, SendHalf};
use transport_client::{ClientReader, ClientTransport, ClientWriter, RawMessage};

use crate::fixture::{Master, WAIT};

/// One frame from the master.
#[derive(Debug)]
pub(crate) enum Incoming {
    Frame(FrameHeader, ServerBody),
    Closed,
}

/// What the bootstrap produced.
#[derive(Debug)]
pub(crate) enum Boot {
    Welcome(Box<Client>),
    Reject(Reject),
    /// The master closed before answering.
    Closed,
}

impl Boot {
    pub(crate) fn welcome(self) -> Client {
        match self {
            Self::Welcome(client) => *client,
            other => panic!("expected a welcome, got {other:?}"),
        }
    }

    pub(crate) fn reject(self) -> Reject {
        match self {
            Self::Reject(reject) => reject,
            other => panic!("expected a reject, got {other:?}"),
        }
    }
}

/// A connected, handshaken client.
pub(crate) struct Client {
    reader: ClientReader,
    writer: ClientWriter,
    send: SendHalf,
    recv: RecvHalf,
    codec: Box<dyn Codec>,
    pub(crate) welcome: Option<Welcome>,
    next_corr: u32,
    /// Every plaintext frame the master sent on this connection.
    pub(crate) seen: Vec<Vec<u8>>,
    pushes: VecDeque<(FrameHeader, ServerBody)>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Client").finish_non_exhaustive()
    }
}

pub(crate) fn device_key() -> NoiseKeyPair {
    crypto::generate_noise_keypair().expect("keypair")
}

pub(crate) fn hello(master: MasterId, codec: WireCodec) -> Hello {
    Hello {
        protocol: ProtocolRange::V10,
        codecs: vec![CodecName::from(codec)],
        master_id: master,
        client: ClientInfo {
            kind: String::from("cli"),
            name: String::from("test"),
            build: String::from("0"),
        },
        capabilities: Vec::new(),
        idle_ms: 45_000,
        ext: BootstrapExt::default(),
    }
}

impl Client {
    /// Handshakes with `key` against `prologue_master`, without sending `Hello`.
    pub(crate) async fn handshake(
        master: &Master,
        key: NoiseKeyPair,
        prologue_master: MasterId,
        codec: WireCodec,
    ) -> Option<Self> {
        let transport = ClientTransport::connect_until(&master.url, Instant::now() + WAIT)
            .await
            .expect("connect");
        let (mut reader, mut writer) = transport.into_split();
        let pinned = StaticPublicKey::from_bytes(master.key());
        let mut handshake =
            ClientHandshake::new(ClientConfig::new(key, pinned, prologue_master.into_bytes()))
                .expect("handshake");
        let first = handshake.start().expect("message 1");
        writer
            .send_until(RawMessage::from_vec(first), Instant::now() + WAIT)
            .await
            .expect("send message 1");
        let second = reader.recv_until(Instant::now() + WAIT).await.ok()??;
        let third = handshake.receive(second.as_bytes()).ok()?;
        writer
            .send_until(RawMessage::from_vec(third), Instant::now() + WAIT)
            .await
            .ok()?;
        let channel = handshake.finish().ok()?;
        let (send, recv) = channel.into_halves();
        Some(Self {
            reader,
            writer,
            send,
            recv,
            codec: codec_of(codec),
            welcome: None,
            next_corr: 0,
            seen: Vec::new(),
            pushes: VecDeque::new(),
        })
    }

    /// Handshakes and sends `hello`.
    pub(crate) async fn boot(master: &Master, key: NoiseKeyPair, hello: Hello) -> Boot {
        let codec = hello
            .codecs
            .first()
            .and_then(CodecName::codec)
            .unwrap_or(WireCodec::Postcard);
        let mut client = Self::handshake(master, key, master.runtime.master_id(), codec)
            .await
            .expect("handshake");
        let frame = codec_json::encode_hello(&hello).expect("hello").into_vec();
        client.send_plain(frame).await;
        let Some(plaintext) = client.recv_plain().await else {
            return Boot::Closed;
        };
        match codec_json::decode_server_bootstrap(&plaintext).expect("bootstrap answer") {
            codec_json::ServerBootstrap::Welcome(welcome) => {
                client.welcome = Some(welcome);
                Boot::Welcome(Box::new(client))
            }
            codec_json::ServerBootstrap::Reject(reject) => Boot::Reject(reject),
        }
    }

    /// The master's bootstrap answer to a raw first frame.
    pub(crate) async fn bootstrap_answer(&mut self) -> Option<codec_json::ServerBootstrap> {
        let plaintext = self.recv_plain().await?;
        codec_json::decode_server_bootstrap(&plaintext).ok()
    }

    /// Connects with a fresh key and returns an unpaired client.
    pub(crate) async fn unpaired(master: &Master, codec: WireCodec) -> Self {
        Self::boot(
            master,
            device_key(),
            hello(master.runtime.master_id(), codec),
        )
        .await
        .welcome()
    }

    /// Connects with a fresh key and pairs through a new invite.
    pub(crate) async fn paired(master: &Master, codec: WireCodec) -> Self {
        Self::paired_with_key(master, codec, device_key()).await
    }

    pub(crate) async fn paired_with_key(
        master: &Master,
        codec: WireCodec,
        key: NoiseKeyPair,
    ) -> Self {
        let (invite, code) = invite(master).await;
        let mut client = Self::boot(master, key, hello(master.runtime.master_id(), codec))
            .await
            .welcome();
        match client.request(pair_body(invite, code)).await {
            ServerBody::Paired(_) => client,
            other => panic!("expected paired, got {other:?}"),
        }
    }

    pub(crate) async fn send_plain(&mut self, plaintext: Vec<u8>) {
        let frame = self.send.encrypt(&plaintext).expect("encrypt");
        self.writer
            .send_until(RawMessage::from_vec(frame), Instant::now() + WAIT)
            .await
            .expect("send");
    }

    async fn recv_plain(&mut self) -> Option<Vec<u8>> {
        self.recv_plain_until(Instant::now() + WAIT).await
    }

    async fn recv_plain_until(&mut self, until: Instant) -> Option<Vec<u8>> {
        let message = self.reader.recv_until(until).await.ok()??;
        let plaintext = self.recv.decrypt(message.as_bytes()).ok()?;
        self.seen.push(plaintext.clone());
        Some(plaintext)
    }

    /// Sends `body` with a fresh corr and the given sub; returns the corr.
    pub(crate) async fn send(&mut self, body: ClientBody, sub: SubId) -> Corr {
        self.next_corr = self.next_corr.wrapping_add(1);
        let corr = Corr(self.next_corr);
        self.send_with(body, corr, sub).await;
        corr
    }

    /// Sends `body` when it fits one frame in this codec; `None` when it does not.
    pub(crate) async fn try_send(&mut self, body: ClientBody, sub: SubId) -> Option<Corr> {
        let corr = Corr(self.next_corr.wrapping_add(1));
        let parts = FrameHeaderParts {
            flags: FrameFlags::empty(),
            corr,
            sub,
        };
        let frame = self
            .codec
            .encode(parts, &Body::Client(body), MAX_BODY)
            .ok()?
            .into_vec();
        self.next_corr = corr.0;
        self.send_plain(frame).await;
        Some(corr)
    }

    pub(crate) async fn send_with(&mut self, body: ClientBody, corr: Corr, sub: SubId) {
        let parts = FrameHeaderParts {
            flags: FrameFlags::empty(),
            corr,
            sub,
        };
        let frame = self
            .codec
            .encode(parts, &Body::Client(body), MAX_BODY)
            .expect("encode")
            .into_vec();
        self.send_plain(frame).await;
    }

    /// The next frame, including queued pushes.
    pub(crate) async fn next(&mut self) -> Incoming {
        if let Some((header, body)) = self.pushes.pop_front() {
            return Incoming::Frame(header, body);
        }
        self.next_until(Instant::now() + WAIT).await
    }

    pub(crate) async fn next_until(&mut self, until: Instant) -> Incoming {
        let Some(plaintext) = self.recv_plain_until(until).await else {
            return Incoming::Closed;
        };
        let context = DecodeContext {
            direction: Direction::ServerToClient,
            max_body: MAX_BODY,
        };
        match self
            .codec
            .decode(&plaintext, context)
            .expect("readable header")
        {
            Decoded::Known {
                header,
                body: Body::Server(body),
            } => Incoming::Frame(header, body),
            other => panic!("undecodable server frame: {other:?}"),
        }
    }

    /// Waits for the frame answering `corr`; pushes are kept for [`Self::next`].
    pub(crate) async fn reply(&mut self, corr: Corr) -> ServerBody {
        // A reply that overtook an earlier one waits among the kept frames.
        if let Some(index) = self
            .pushes
            .iter()
            .position(|(header, _)| header.corr == corr)
            && let Some((_, body)) = self.pushes.remove(index)
        {
            return body;
        }
        loop {
            match self.next_until(Instant::now() + WAIT).await {
                Incoming::Frame(header, body) if header.corr == corr => return body,
                Incoming::Frame(header, body) => self.pushes.push_back((header, body)),
                Incoming::Closed => panic!("closed before the reply to {corr:?}"),
            }
        }
    }

    pub(crate) async fn request(&mut self, body: ClientBody) -> ServerBody {
        let corr = self.send(body, SubId(0)).await;
        self.reply(corr).await
    }

    /// The next frame on `sub`, skipping other subs' frames.
    pub(crate) async fn push(&mut self, sub: SubId) -> ServerBody {
        self.push_frame(sub).await.1
    }

    /// Makes a frame of [`Self::push_frame`] the next one again.
    pub(crate) fn put_back(&mut self, header: FrameHeader, body: ServerBody) {
        self.pushes.push_front((header, body));
    }

    /// [`Self::push`] with the frame's header.
    pub(crate) async fn push_frame(&mut self, sub: SubId) -> (FrameHeader, ServerBody) {
        let mut kept = VecDeque::new();
        let found = loop {
            match self.next().await {
                Incoming::Frame(header, body) if header.sub == sub && header.corr == Corr(0) => {
                    break (header, body);
                }
                Incoming::Frame(header, body) => kept.push_back((header, body)),
                Incoming::Closed => panic!("closed while waiting for a push on {sub:?}"),
            }
        };
        kept.extend(self.pushes.drain(..));
        self.pushes = kept;
        found
    }

    /// Whether the master closes the connection within `within`, skipping frames.
    pub(crate) async fn closes_within(&mut self, within: Duration) -> bool {
        let until = Instant::now() + within;
        loop {
            match self.next_until(until).await {
                Incoming::Closed => return Instant::now() < until,
                Incoming::Frame(..) => {}
            }
        }
    }
}

fn codec_of(codec: WireCodec) -> Box<dyn Codec> {
    match codec {
        WireCodec::Postcard => Box::new(codec_postcard::PostcardCodec),
        WireCodec::Json => Box::new(codec_json::JsonCodec),
    }
}

pub(crate) fn pair_body(invite: InviteId, code: [u8; 16]) -> ClientBody {
    ClientBody::Pair(Pair {
        invite_id: invite,
        code: PairingCode::from_bytes(code),
        device_name: String::from("laptop"),
        device_kind: DeviceKind::CLI,
    })
}

/// A fresh invite created as the master: its id and one-time code.
pub(crate) async fn invite(master: &Master) -> (InviteId, [u8; 16]) {
    let command = master_runtime::CreateInvite {
        label: catalog::InviteLabel::try_from("test").unwrap(),
        ttl: catalog::InviteTtl::try_from(Duration::from_secs(600)).unwrap(),
    };
    let created = master
        .runtime
        .create_invite(command, catalog::Actor::Master, None)
        .await
        .unwrap()
        .value;
    let code = *created.code.expect("first run has a code").as_bytes();
    (created.invite.parts().invite_id, code)
}

/// The error answering a request, or a panic naming what came instead.
pub(crate) fn error(body: ServerBody) -> WireError {
    match body {
        ServerBody::WireError(error) => error,
        other => panic!("expected an error, got {other:?}"),
    }
}
