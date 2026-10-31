//! Real relay on a local port, real WebSocket clients.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use buro_relay::{router, Config, Relay};
use buro_remote_crypto::Identity;
use buro_remote_protocol::relay::{relay_auth_payload, PeerRole, RelayFrame};
use futures_util::{SinkExt, StreamExt};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

type Ws = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;

async fn start(cfg: Config) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router(Relay::new(cfg)))
            .await
            .unwrap();
    });
    format!("ws://{addr}/v1/ws")
}

async fn recv(ws: &mut Ws) -> RelayFrame {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("timeout")
            .expect("closed")
            .expect("ws error");
        if let Message::Text(t) = m {
            return serde_json::from_str(&t).unwrap();
        }
    }
}

async fn send(ws: &mut Ws, f: &RelayFrame) {
    ws.send(Message::Text(serde_json::to_string(f).unwrap()))
        .await
        .unwrap();
}

async fn connect(url: &str, id: &Identity, role: PeerRole, host_id: Option<&str>) -> Ws {
    let tcp =
        tokio::net::TcpStream::connect(url.trim_start_matches("ws://").split('/').next().unwrap())
            .await
            .unwrap();
    let (mut ws, _) = tokio_tungstenite::client_async(url, tcp).await.unwrap();
    let RelayFrame::Challenge { nonce } = recv(&mut ws).await else {
        panic!("expected challenge")
    };
    send(
        &mut ws,
        &RelayFrame::Auth {
            role,
            public_key: id.sign_public_b64(),
            signature: id.sign_b64(&relay_auth_payload(role, &nonce)),
            host_id: host_id.map(String::from),
        },
    )
    .await;
    ws
}

async fn expect_ready(ws: &mut Ws) -> String {
    match recv(ws).await {
        RelayFrame::Ready { id } => id,
        other => panic!("expected ready, got {other:?}"),
    }
}

#[tokio::test]
async fn routes_between_host_and_device() {
    let url = start(Config::default()).await;
    let host = Identity::generate().unwrap();
    let dev = Identity::generate().unwrap();
    let hid = host.id("h_");
    let mut h = connect(&url, &host, PeerRole::Host, None).await;
    assert_eq!(expect_ready(&mut h).await, hid);
    let mut d = connect(&url, &dev, PeerRole::Device, Some(&hid)).await;
    let did = expect_ready(&mut d).await;
    assert_eq!(did, dev.id("d_"));
    assert_eq!(recv(&mut d).await, RelayFrame::HostStatus { online: true });
    assert_eq!(
        recv(&mut h).await,
        RelayFrame::PeerOpen { peer: did.clone() }
    );

    send(
        &mut d,
        &RelayFrame::Send {
            peer: Some("ignored".into()),
            data: "AQ==".into(),
        },
    )
    .await;
    assert_eq!(
        recv(&mut h).await,
        RelayFrame::Data {
            peer: Some(did.clone()),
            data: "AQ==".into()
        }
    );
    send(
        &mut h,
        &RelayFrame::Send {
            peer: Some(did.clone()),
            data: "Ag==".into(),
        },
    )
    .await;
    assert_eq!(
        recv(&mut d).await,
        RelayFrame::Data {
            peer: None,
            data: "Ag==".into()
        }
    );

    // Host goes away: the device is told, then sees it come back.
    h.close(None).await.unwrap();
    assert_eq!(recv(&mut d).await, RelayFrame::HostStatus { online: false });
    send(
        &mut d,
        &RelayFrame::Send {
            peer: None,
            data: "Aw==".into(),
        },
    )
    .await;
    assert!(matches!(recv(&mut d).await, RelayFrame::Error { code, .. } if code == "host_offline"));
    let mut h2 = connect(&url, &host, PeerRole::Host, None).await;
    expect_ready(&mut h2).await;
    assert_eq!(
        recv(&mut h2).await,
        RelayFrame::PeerOpen { peer: did.clone() }
    );
    assert_eq!(recv(&mut d).await, RelayFrame::HostStatus { online: true });

    d.close(None).await.unwrap();
    assert_eq!(recv(&mut h2).await, RelayFrame::PeerClose { peer: did });
}

#[tokio::test]
async fn rejects_bad_signatures() {
    let url = start(Config::default()).await;
    let a = Identity::generate().unwrap();
    let b = Identity::generate().unwrap();
    let tcp =
        tokio::net::TcpStream::connect(url.trim_start_matches("ws://").split('/').next().unwrap())
            .await
            .unwrap();
    let (mut ws, _) = tokio_tungstenite::client_async(&url, tcp).await.unwrap();
    let RelayFrame::Challenge { nonce } = recv(&mut ws).await else {
        panic!()
    };
    // Key of `a`, signature by `b`: someone claiming another host's id.
    send(
        &mut ws,
        &RelayFrame::Auth {
            role: PeerRole::Host,
            public_key: a.sign_public_b64(),
            signature: b.sign_b64(&relay_auth_payload(PeerRole::Host, &nonce)),
            host_id: None,
        },
    )
    .await;
    assert!(matches!(recv(&mut ws).await, RelayFrame::Error { code, .. } if code == "auth_failed"));
    // A signature for the device role can't be replayed as host either.
    let tcp =
        tokio::net::TcpStream::connect(url.trim_start_matches("ws://").split('/').next().unwrap())
            .await
            .unwrap();
    let (mut ws, _) = tokio_tungstenite::client_async(&url, tcp).await.unwrap();
    let RelayFrame::Challenge { nonce } = recv(&mut ws).await else {
        panic!()
    };
    send(
        &mut ws,
        &RelayFrame::Auth {
            role: PeerRole::Host,
            public_key: a.sign_public_b64(),
            signature: a.sign_b64(&relay_auth_payload(PeerRole::Device, &nonce)),
            host_id: None,
        },
    )
    .await;
    assert!(matches!(recv(&mut ws).await, RelayFrame::Error { code, .. } if code == "auth_failed"));
}

#[tokio::test]
async fn hosts_only_reach_their_own_devices_and_can_revoke() {
    let url = start(Config::default()).await;
    let h1 = Identity::generate().unwrap();
    let h2 = Identity::generate().unwrap();
    let dev = Identity::generate().unwrap();
    let mut a = connect(&url, &h1, PeerRole::Host, None).await;
    let hid1 = expect_ready(&mut a).await;
    let mut b = connect(&url, &h2, PeerRole::Host, None).await;
    expect_ready(&mut b).await;
    let mut d = connect(&url, &dev, PeerRole::Device, Some(&hid1)).await;
    let did = expect_ready(&mut d).await;
    recv(&mut d).await; // host_status
    recv(&mut a).await; // peer_open

    send(
        &mut b,
        &RelayFrame::Send {
            peer: Some(did.clone()),
            data: "AA==".into(),
        },
    )
    .await;
    assert!(matches!(recv(&mut b).await, RelayFrame::Error { code, .. } if code == "peer_offline"));
    send(&mut b, &RelayFrame::Kick { peer: did.clone() }).await;

    send(&mut a, &RelayFrame::Kick { peer: did.clone() }).await;
    assert!(matches!(recv(&mut d).await, RelayFrame::Error { code, .. } if code == "revoked"));
    assert_eq!(recv(&mut a).await, RelayFrame::PeerClose { peer: did });
}

#[tokio::test]
async fn rate_limits_and_frame_rules() {
    let url = start(Config {
        device_rate: (1.0, 3.0),
        ..Config::default()
    })
    .await;
    let host = Identity::generate().unwrap();
    let dev = Identity::generate().unwrap();
    let mut h = connect(&url, &host, PeerRole::Host, None).await;
    let hid = expect_ready(&mut h).await;
    let mut d = connect(&url, &dev, PeerRole::Device, Some(&hid)).await;
    expect_ready(&mut d).await;
    recv(&mut d).await;
    // A device may not kick anyone.
    send(&mut d, &RelayFrame::Kick { peer: "d_x".into() }).await;
    assert!(matches!(recv(&mut d).await, RelayFrame::Error { code, .. } if code == "bad_frame"));
    for _ in 0..5 {
        send(
            &mut d,
            &RelayFrame::Send {
                peer: None,
                data: "AA==".into(),
            },
        )
        .await;
    }
    let mut limited = false;
    for _ in 0..5 {
        if let RelayFrame::Error { code, .. } = recv(&mut d).await {
            if code == "rate_limited" {
                limited = true;
                break;
            }
        }
    }
    assert!(limited);
}
