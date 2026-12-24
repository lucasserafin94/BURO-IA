//! The connection to the BURO Relay: dials out, proves who this computer is,
//! moves frames, and connects again when the line drops. What the frames
//! mean is up to the [`Endpoint`] (the host worker).

use super::HostCmd;
use buro_remote_crypto::Identity;
use buro_remote_protocol::relay::{relay_auth_payload, PeerRole, RelayFrame};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::{timeout, Instant};
use tokio_tungstenite::tungstenite::{Error as WsError, Message as Ws};
use tokio_util::sync::CancellationToken;

const SILENT: &str = "relay sem resposta";
const CLOSED: &str = "relay fechou a conexão";

pub(super) struct Timing {
    connect: Duration,
    /// Wait for the relay's challenge.
    challenge: Duration,
    ping: Duration,
    /// Longest time without any frame (the relay answers every ping and
    /// sends its own) before the connection is taken as dead.
    silence: Duration,
    /// First and longest wait before connecting again.
    retry_first: Duration,
    retry_max: Duration,
    /// A connection that lasted this long was a good one.
    stable: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        let ping = Duration::from_secs(25);
        Self {
            connect: Duration::from_secs(15),
            challenge: Duration::from_secs(10),
            ping,
            silence: ping.mul_f64(2.5),
            retry_first: Duration::from_secs(1),
            retry_max: Duration::from_secs(30),
            stable: Duration::from_secs(10),
        }
    }
}

/// What the connection serves. Its calls run inside the loop that carries
/// every phone's messages: nothing slow belongs in them.
pub(super) trait Endpoint {
    fn identity(&self) -> &Identity;
    fn host_id(&self) -> &str;
    fn on_ready(&mut self);
    /// The connection ended; `error` is `None` when it was asked to stop.
    fn on_lost(&mut self, error: Option<&str>);
    fn on_peer_close(&mut self, peer: &str);
    fn on_data(&mut self, peer: &str, data: &str);
    fn on_cmd(&mut self, cmd: HostCmd);
    /// Frames to send, in order.
    fn take_out(&mut self) -> Vec<RelayFrame>;
}

/// Quick drops in a row, right after connecting, before the waits grow.
const QUICK_DROPS: u32 = 3;

#[derive(Default)]
struct Backoff {
    failures: u32,
    quick_drops: u32,
}

impl Backoff {
    /// The wait before the next connection. `ready_for` is how long the last
    /// one worked (`None` when the relay never accepted it), `random` is in
    /// 0..=1. A connection that worked starts over from the first wait; only
    /// a relay that keeps accepting and dropping at once is slowed down.
    fn next(&mut self, ready_for: Option<Duration>, t: &Timing, random: f64) -> Duration {
        if let Some(lasted) = ready_for {
            self.quick_drops = if lasted < t.stable {
                self.quick_drops + 1
            } else {
                0
            };
            self.failures = self.quick_drops.saturating_sub(QUICK_DROPS);
        }
        let wait = t
            .retry_first
            .saturating_mul(1 << self.failures.min(10))
            .min(t.retry_max);
        self.failures = self.failures.saturating_add(1);
        // Up to a quarter less, so computers don't return all at once when
        // a relay restarts.
        wait.mul_f64(1.0 - 0.25 * random)
    }
}

/// Stays connected until `cancel`, or until nobody can send commands.
pub(super) async fn run<E: Endpoint>(
    ep: &mut E,
    relay_url: &str,
    rx: &mut mpsc::UnboundedReceiver<HostCmd>,
    cancel: &CancellationToken,
    t: &Timing,
) {
    let mut backoff = Backoff::default();
    while !cancel.is_cancelled() {
        let mut ready_at = None;
        let res = connection(ep, relay_url, rx, cancel, t, &mut ready_at).await;
        ep.on_lost(res.as_ref().err().map(String::as_str));
        if res.is_ok() {
            break;
        }
        let random = f64::from(uuid::Uuid::new_v4().as_bytes()[0]) / 255.0;
        let wait = backoff.next(ready_at.map(|at: Instant| at.elapsed()), t, random);
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep(wait) => {}
        }
    }
}

/// Sends one frame. A dead line with full buffers would block here, out of
/// reach of the silence check in the loop. A cancel gives up on the frame;
/// the loop sees it next.
async fn send<S>(sink: &mut S, m: Ws, cancel: &CancellationToken, t: &Timing) -> Result<(), String>
where
    S: Sink<Ws, Error = WsError> + Unpin,
{
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Ok(()),
        r = timeout(t.silence, sink.send(m)) => r
            .map_err(|_| SILENT.to_string())?
            .map_err(|e| e.to_string()),
    }
}

fn frame_text(f: &RelayFrame) -> Ws {
    Ws::Text(serde_json::to_string(f).unwrap_or_default())
}

/// Opens the socket and answers the relay's challenge.
async fn open<E: Endpoint>(
    ep: &E,
    relay_url: &str,
    cancel: &CancellationToken,
    t: &Timing,
) -> Result<
    (
        impl Sink<Ws, Error = WsError> + Unpin,
        impl Stream<Item = Result<Ws, WsError>> + Unpin,
    ),
    String,
> {
    let url = format!("{}/v1/ws", relay_url.trim_end_matches('/'));
    let (ws, _) = timeout(t.connect, tokio_tungstenite::connect_async(url.as_str()))
        .await
        .map_err(|_| "tempo esgotado".to_string())?
        .map_err(|e| e.to_string())?;
    let (mut sink, mut stream) = ws.split();
    let challenge = timeout(t.challenge, stream.next())
        .await
        .map_err(|_| "relay não respondeu".to_string())?;
    let nonce = match challenge {
        Some(Ok(Ws::Text(text))) => match serde_json::from_str::<RelayFrame>(&text) {
            Ok(RelayFrame::Challenge { nonce }) => nonce,
            _ => return Err("resposta inesperada do relay".into()),
        },
        _ => return Err(CLOSED.into()),
    };
    let id = ep.identity();
    let auth = RelayFrame::Auth {
        role: PeerRole::Host,
        public_key: id.sign_public_b64(),
        signature: id.sign_b64(&relay_auth_payload(PeerRole::Host, &nonce)),
        host_id: None,
    };
    send(&mut sink, frame_text(&auth), cancel, t).await?;
    Ok((sink, stream))
}

/// One connection, from dialling to its end. `Ok` means stop for good.
async fn connection<E: Endpoint>(
    ep: &mut E,
    relay_url: &str,
    rx: &mut mpsc::UnboundedReceiver<HostCmd>,
    cancel: &CancellationToken,
    t: &Timing,
    ready_at: &mut Option<Instant>,
) -> Result<(), String> {
    let (mut sink, mut stream) = tokio::select! {
        _ = cancel.cancelled() => return Ok(()),
        r = open(ep, relay_url, cancel, t) => r?,
    };
    let mut ping = tokio::time::interval(t.ping);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_rx = Instant::now();
    loop {
        let mut ping_due = false;
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = timeout(Duration::from_secs(2), sink.close()).await;
                return Ok(());
            }
            msg = stream.next() => {
                let msg = msg.ok_or(CLOSED)?.map_err(|e| e.to_string())?;
                last_rx = Instant::now();
                match msg {
                    Ws::Text(text) => {
                        let Ok(f) = serde_json::from_str::<RelayFrame>(&text) else { continue };
                        match f {
                            RelayFrame::Ready { id } => {
                                if id != ep.host_id() {
                                    return Err("relay devolveu outro id".into());
                                }
                                *ready_at = Some(Instant::now());
                                ep.on_ready();
                                tracing::info!("remote: connected to relay");
                            }
                            RelayFrame::PeerClose { peer } => ep.on_peer_close(&peer),
                            RelayFrame::Data { peer: Some(peer), data } => ep.on_data(&peer, &data),
                            RelayFrame::Error { code, message } => {
                                tracing::debug!(%code, %message, "relay error");
                            }
                            _ => {}
                        }
                    }
                    Ws::Close(_) => return Err(CLOSED.into()),
                    // Pongs, and the relay's own pings.
                    _ => {}
                }
            }
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { return Ok(()) };
                ep.on_cmd(cmd);
            }
            _ = ping.tick() => ping_due = true,
            _ = tokio::time::sleep_until(last_rx + t.silence) => return Err(SILENT.into()),
        }
        let sending = Instant::now();
        if ping_due {
            send(&mut sink, Ws::Ping(Vec::new()), cancel, t).await?;
        }
        for f in ep.take_out() {
            send(&mut sink, frame_text(&f), cancel, t).await?;
        }
        // Nothing is read while a long reply goes out on a slow line: that
        // time is not the relay's silence.
        last_rx += sending.elapsed();
    }
}

#[cfg(test)]
mod tests {
    use super::super::uploads::{Chunk, Uploads};
    use super::*;
    use buro_remote_protocol::Message;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use tokio::net::{TcpListener, TcpStream};
    use tokio_tungstenite::WebSocketStream;

    #[derive(Debug, PartialEq)]
    enum Seen {
        Ready,
        Lost(Option<String>),
    }

    /// Any frame from a phone is a whole voice message, whose "conversion"
    /// waits for `convert`; any `SendTo` becomes a frame to that phone, or
    /// a big answer when it names a conversation.
    struct Fake {
        id: Identity,
        host_id: String,
        seen: mpsc::UnboundedSender<Seen>,
        out: Vec<RelayFrame>,
        dir: PathBuf,
        uploads: Arc<Uploads>,
        convert: Arc<Mutex<Option<std::sync::mpsc::Receiver<()>>>>,
    }

    impl Endpoint for Fake {
        fn identity(&self) -> &Identity {
            &self.id
        }
        fn host_id(&self) -> &str {
            &self.host_id
        }
        fn on_ready(&mut self) {
            let _ = self.seen.send(Seen::Ready);
        }
        fn on_lost(&mut self, error: Option<&str>) {
            let _ = self.seen.send(Seen::Lost(error.map(String::from)));
        }
        fn on_peer_close(&mut self, _peer: &str) {}
        fn on_data(&mut self, peer: &str, data: &str) {
            let convert = self.convert.lock().unwrap().take().unwrap();
            self.uploads
                .accept(
                    Chunk {
                        peer,
                        upload_id: "voz",
                        name: "voz.m4a",
                        total: buro_remote_crypto::unb64(data).unwrap().len() as u64,
                        offset: 0,
                        data,
                        last: true,
                    },
                    &self.dir,
                    move |path, _| {
                        let _ = convert.recv();
                        std::fs::read_to_string(path).map_err(|e| e.to_string())
                    },
                    |_| {},
                )
                .unwrap();
        }
        fn on_cmd(&mut self, cmd: HostCmd) {
            if let HostCmd::SendTo {
                peer,
                conversation_id,
                ..
            } = cmd
            {
                let (frames, data) = match conversation_id {
                    Some(_) => (BIG_FRAMES, "x".repeat(4 << 20)),
                    None => (1, "answer".into()),
                };
                for _ in 0..frames {
                    self.out.push(RelayFrame::Send {
                        peer: Some(peer.clone()),
                        data: data.clone(),
                    });
                }
            }
        }
        fn take_out(&mut self) -> Vec<RelayFrame> {
            std::mem::take(&mut self.out)
        }
    }

    /// Frames of 4 MB in a big answer, sent in one go.
    const BIG_FRAMES: usize = 6;

    fn big_answer() -> HostCmd {
        HostCmd::SendTo {
            peer: "d_x".into(),
            conversation_id: Some("c".into()),
            message: Message::Pong,
        }
    }

    struct Host {
        host_id: String,
        seen: mpsc::UnboundedReceiver<Seen>,
        cmd: mpsc::UnboundedSender<HostCmd>,
        cancel: CancellationToken,
        uploads: Arc<Uploads>,
        /// Lets the voice message conversion end.
        converted: std::sync::mpsc::Sender<()>,
        _dir: tempfile::TempDir,
    }

    impl Drop for Host {
        fn drop(&mut self) {
            self.cancel.cancel();
        }
    }

    fn start(addr: std::net::SocketAddr, id: Identity, t: Timing) -> Host {
        let dir = tempfile::tempdir().unwrap();
        let (seen_tx, seen) = mpsc::unbounded_channel();
        let (cmd, mut rx) = mpsc::unbounded_channel();
        let (converted, convert) = std::sync::mpsc::channel();
        let cancel = CancellationToken::new();
        let mut ep = Fake {
            host_id: id.id("h_"),
            id,
            seen: seen_tx,
            out: Vec::new(),
            dir: dir.path().to_path_buf(),
            uploads: Arc::default(),
            convert: Arc::new(Mutex::new(Some(convert))),
        };
        let host = Host {
            host_id: ep.host_id.clone(),
            seen,
            cmd,
            cancel: cancel.clone(),
            uploads: ep.uploads.clone(),
            converted,
            _dir: dir,
        };
        tokio::spawn(async move {
            run(&mut ep, &format!("ws://{addr}"), &mut rx, &cancel, &t).await;
        });
        host
    }

    async fn soon<T>(what: &str, f: impl std::future::Future<Output = T>) -> T {
        timeout(Duration::from_secs(10), f)
            .await
            .unwrap_or_else(|_| panic!("{what}"))
    }

    /// Short waits; `silence` is still several pings long.
    fn fast() -> Timing {
        Timing {
            ping: Duration::from_millis(100),
            silence: Duration::from_millis(1000),
            retry_first: Duration::from_millis(200),
            ..Timing::default()
        }
    }

    /// The relay's side of the greeting, by hand.
    async fn greet(listener: &TcpListener, host_id: &str) -> WebSocketStream<TcpStream> {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let challenge = RelayFrame::Challenge { nonce: "n".into() };
        ws.send(frame_text(&challenge)).await.unwrap();
        assert!(matches!(ws.next().await, Some(Ok(Ws::Text(_)))));
        let ready = RelayFrame::Ready { id: host_id.into() };
        ws.send(frame_text(&ready)).await.unwrap();
        ws
    }

    #[tokio::test]
    async fn a_silent_relay_is_dropped_and_dialled_again() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let id = Identity::generate().unwrap();
        let mut host = start(listener.local_addr().unwrap(), id, fast());
        // Keeps the socket open but never reads it again: no pong comes back.
        let _held = soon("no first connection", greet(&listener, &host.host_id)).await;
        assert_eq!(host.seen.recv().await, Some(Seen::Ready));
        let lost = soon("a silent relay stayed connected", host.seen.recv()).await;
        assert_eq!(lost, Some(Seen::Lost(Some(SILENT.into()))));
        let _again = soon("never dialled again", greet(&listener, &host.host_id)).await;
        assert_eq!(host.seen.recv().await, Some(Seen::Ready));
    }

    #[tokio::test]
    async fn a_line_that_takes_no_more_bytes_is_dropped() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let id = Identity::generate().unwrap();
        let mut host = start(listener.local_addr().unwrap(), id, fast());
        let _held = soon("no connection", greet(&listener, &host.host_id)).await;
        assert_eq!(host.seen.recv().await, Some(Seen::Ready));
        // More than the socket buffers hold: the send itself blocks.
        for _ in 0..2 {
            assert!(host.cmd.send(big_answer()).is_ok());
        }
        let lost = soon("stuck sending", host.seen.recv()).await;
        assert_eq!(lost, Some(Seen::Lost(Some(SILENT.into()))));
    }

    #[tokio::test]
    async fn turning_it_off_does_not_wait_for_a_blocked_send() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let id = Identity::generate().unwrap();
        let t = Timing {
            silence: Duration::from_secs(60),
            ..fast()
        };
        let mut host = start(listener.local_addr().unwrap(), id, t);
        let _held = soon("no connection", greet(&listener, &host.host_id)).await;
        assert_eq!(host.seen.recv().await, Some(Seen::Ready));
        for _ in 0..2 {
            assert!(host.cmd.send(big_answer()).is_ok());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        host.cancel.cancel();
        let lost = soon("did not stop", host.seen.recv()).await;
        assert_eq!(lost, Some(Seen::Lost(None)));
    }

    #[tokio::test]
    async fn a_long_reply_on_a_slow_line_is_not_silence() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let id = Identity::generate().unwrap();
        let mut host = start(listener.local_addr().unwrap(), id, fast());
        let mut ws = soon("no connection", greet(&listener, &host.host_id)).await;
        assert_eq!(host.seen.recv().await, Some(Seen::Ready));
        // The relay talks all the time but takes each answer slowly, so the
        // host is sending for longer than the silence limit.
        for _ in 0..6 {
            assert!(host.cmd.send(big_answer()).is_ok());
            for _ in 0..BIG_FRAMES {
                tokio::time::sleep(Duration::from_millis(300)).await;
                ws.send(Ws::Ping(Vec::new())).await.unwrap();
                while let Some(Ok(m)) = soon("nothing sent", ws.next()).await {
                    if matches!(m, Ws::Text(_)) {
                        break;
                    }
                }
            }
        }
        assert!(host.seen.try_recv().is_err(), "dropped a working line");
    }

    #[tokio::test]
    async fn a_quiet_relay_that_answers_pings_stays_connected() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(buro_relay::serve_on(listener));
        let mut host = start(addr, Identity::generate().unwrap(), fast());
        assert_eq!(
            soon("not connected", host.seen.recv()).await,
            Some(Seen::Ready)
        );
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert!(host.seen.try_recv().is_err(), "dropped a healthy relay");
        host.cancel.cancel();
        assert_eq!(
            soon("did not stop", host.seen.recv()).await,
            Some(Seen::Lost(None))
        );
    }

    #[tokio::test]
    async fn after_a_working_connection_the_first_wait_is_short_again() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let id = Identity::generate().unwrap();
        let mut host = start(listener.local_addr().unwrap(), id, fast());
        // Four failures: the next wait would be 3.2 s.
        for _ in 0..4 {
            drop(soon("no connection", listener.accept()).await.unwrap());
        }
        let line = soon("no connection", greet(&listener, &host.host_id)).await;
        // Dropped before the host reads it, "ready" may never arrive, and it
        // would be one more failure.
        while soon("not connected", host.seen.recv()).await != Some(Seen::Ready) {}
        drop(line);
        let at = Instant::now();
        soon("never dialled again", listener.accept())
            .await
            .unwrap();
        let waited = at.elapsed();
        assert!(waited < Duration::from_millis(1500), "{waited:?}");
    }

    #[test]
    fn waits_grow_only_while_it_does_not_work() {
        let t = Timing::default();
        let mut b = Backoff::default();
        let mut next = |ready: Option<u64>| b.next(ready.map(Duration::from_secs), &t, 0.0);
        let secs = |d: Duration| d.as_secs();
        let failing: Vec<u64> = (0..7).map(|_| secs(next(None))).collect();
        assert_eq!(failing, [1, 2, 4, 8, 16, 30, 30]);
        // Hours of a good connection, then a drop, several times over.
        for _ in 0..6 {
            assert_eq!(secs(next(Some(7200))), 1);
        }
        assert_eq!(secs(next(None)), 2);
        // A relay that accepts and drops at once is slowed down after a few.
        let flapping: Vec<u64> = (0..6).map(|_| secs(next(Some(0)))).collect();
        assert_eq!(flapping, [1, 1, 1, 2, 4, 8]);
        assert_eq!(secs(next(Some(7200))), 1);
        // Jitter only shortens the wait.
        let jittered = Backoff::default().next(None, &t, 1.0);
        assert_eq!(jittered, Duration::from_millis(750));
    }

    #[tokio::test]
    async fn answers_flow_while_a_voice_message_is_converted() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(buro_relay::serve_on(listener));
        let mut host = start(addr, Identity::generate().unwrap(), fast());
        assert_eq!(
            soon("not connected", host.seen.recv()).await,
            Some(Seen::Ready)
        );

        let phone = Identity::generate().unwrap();
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/v1/ws"))
            .await
            .unwrap();
        let mut frame = async |send: Option<RelayFrame>| -> RelayFrame {
            if let Some(f) = send {
                ws.send(frame_text(&f)).await.unwrap();
            }
            loop {
                let m = soon("the phone got nothing", ws.next()).await;
                if let Some(Ok(Ws::Text(t))) = m {
                    return serde_json::from_str(&t).unwrap();
                }
            }
        };
        let RelayFrame::Challenge { nonce } = frame(None).await else {
            panic!("no challenge")
        };
        let auth = RelayFrame::Auth {
            role: PeerRole::Device,
            public_key: phone.sign_public_b64(),
            signature: phone.sign_b64(&relay_auth_payload(PeerRole::Device, &nonce)),
            host_id: Some(host.host_id.clone()),
        };
        assert!(matches!(frame(Some(auth)).await, RelayFrame::Ready { .. }));
        assert_eq!(frame(None).await, RelayFrame::HostStatus { online: true });

        let me = phone.id("d_");
        let ask = |host: &Host| {
            let cmd = HostCmd::SendTo {
                peer: me.clone(),
                conversation_id: None,
                message: Message::Pong,
            };
            assert!(host.cmd.send(cmd).is_ok());
        };
        let answer = RelayFrame::Data {
            peer: None,
            data: "answer".into(),
        };
        // The voice message arrives; its conversion does not end.
        let upload = RelayFrame::Send {
            peer: None,
            data: buro_remote_crypto::b64(b"voice"),
        };
        let uploads = host.uploads.clone();
        let arrived = soon("the upload did not arrive", async {
            ask(&host);
            let first = frame(Some(upload)).await;
            assert_eq!(first, answer);
            loop {
                if let Some(a) = uploads.arrived(&me, "voz") {
                    return a;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        // Answers still reach the phone, and the line stays up past the
        // silence limit.
        for _ in 0..3 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            ask(&host);
            assert_eq!(frame(None).await, answer);
        }
        assert!(host.seen.try_recv().is_err(), "the connection dropped");
        host.converted.send(()).unwrap();
        let attached = soon("never finished", arrived.attached()).await;
        assert_eq!(attached.as_deref(), Ok("voice"));
    }
}
