use super::*;

fn pair() -> (Identity, Identity) {
    (Identity::generate().unwrap(), Identity::generate().unwrap())
}

fn handshake(host: &Identity, device: &Identity) -> (Session, Session) {
    let mut i = device.initiator().unwrap();
    let mut r = host.responder().unwrap();
    let m1 = i.write(b"").unwrap();
    r.read(&m1).unwrap();
    let m2 = r.write(b"host").unwrap();
    assert_eq!(i.read(&m2).unwrap(), b"host");
    let m3 = i.write(b"device").unwrap();
    assert_eq!(r.read(&m3).unwrap(), b"device");
    (i.into_session().unwrap(), r.into_session().unwrap())
}

#[test]
fn xx_handshake_authenticates_both_static_keys() {
    let (host, device) = pair();
    let (d, h) = handshake(&host, &device);
    assert_eq!(d.remote_static(), host.noise_public());
    assert_eq!(h.remote_static(), device.noise_public());
    assert_eq!(d.sas(), h.sas());
    assert_eq!(d.sas().len(), 6);
}

#[test]
fn large_messages_are_chunked_and_reassembled() {
    let (host, device) = pair();
    let (mut d, mut h) = handshake(&host, &device);
    let big: Vec<u8> = (0..150_000u32).map(|i| (i % 251) as u8).collect();
    let frames = d.encrypt(&big).unwrap();
    assert_eq!(frames.len(), 3);
    let mut got = None;
    for f in &frames {
        assert!(f.len() <= NOISE_MAX_MESSAGE);
        got = h.decrypt(f).unwrap();
    }
    assert_eq!(got.unwrap(), big);
    let back = h.encrypt(b"ok").unwrap();
    assert_eq!(d.decrypt(&back[0]).unwrap().unwrap(), b"ok");
}

#[test]
fn tampered_frames_are_rejected() {
    let (host, device) = pair();
    let (mut d, mut h) = handshake(&host, &device);
    let mut f = d.encrypt(b"hello").unwrap().remove(0);
    f[3] ^= 1;
    assert!(h.decrypt(&f).is_err());
}

#[test]
fn identity_roundtrip_and_signatures() {
    let a = Identity::generate().unwrap();
    let b = Identity::from_secret(&a.to_secret()).unwrap();
    assert_eq!(a.sign_public(), b.sign_public());
    assert_eq!(a.noise_public(), b.noise_public());
    let sig = a.sign_b64(b"msg");
    assert!(verify(&a.sign_public_b64(), b"msg", &sig));
    assert!(!verify(&a.sign_public_b64(), b"other", &sig));
    assert!(!verify("bad", b"msg", &sig));
    assert!(a.id("d_").starts_with("d_"));
    assert_eq!(a.id("d_").len(), 34);
}

fn hexs(b: &[u8]) -> String {
    hex::encode(b)
}

/// Fixed-key transcript that the TypeScript implementation must reproduce
/// byte for byte (`packages/remote-client/fixtures/crypto.json`).
/// Regenerate with `BURO_UPDATE_FIXTURES=1`.
#[test]
fn interop_fixture() {
    let secret = |n: u8| -> Vec<u8> {
        (0..64u8)
            .map(|i| i.wrapping_mul(7).wrapping_add(n))
            .collect()
    };
    let device = Identity::from_secret(&secret(1)).unwrap();
    let host = Identity::from_secret(&secret(2)).unwrap();
    let de = [0x11u8; 32];
    let he = [0x22u8; 32];
    let mut i = Handshake::with_fixed_keys(true, &secret(1)[32..], &de).unwrap();
    let mut r = Handshake::with_fixed_keys(false, &secret(2)[32..], &he).unwrap();
    let p2 = br#"{"hostId":"h_1","hostName":"PC"}"#;
    let p3 = br#"{"mode":"session","signKey":"k"}"#;
    let m1 = i.write(b"").unwrap();
    r.read(&m1).unwrap();
    let m2 = r.write(p2).unwrap();
    i.read(&m2).unwrap();
    let m3 = i.write(p3).unwrap();
    r.read(&m3).unwrap();
    let mut is = i.into_session().unwrap();
    let mut rs = r.into_session().unwrap();
    let c1 = is.encrypt(b"from device").unwrap().remove(0);
    let c2 = rs.encrypt(b"from host").unwrap().remove(0);
    let c3 = is.encrypt(b"again").unwrap().remove(0);
    assert_eq!(rs.decrypt(&c1).unwrap().unwrap(), b"from device");
    let json = serde_json::json!({
        "deviceSecret": hexs(&secret(1)),
        "hostSecret": hexs(&secret(2)),
        "deviceEphemeral": hexs(&de),
        "hostEphemeral": hexs(&he),
        "deviceNoisePublic": hexs(&device.noise_public()),
        "hostNoisePublic": hexs(&host.noise_public()),
        "deviceSignPublic": hexs(&device.sign_public()),
        "deviceId": device.id("d_"),
        "signature": device.sign_b64(b"buro"),
        "payload2": String::from_utf8_lossy(p2),
        "payload3": String::from_utf8_lossy(p3),
        "msg1": hexs(&m1),
        "msg2": hexs(&m2),
        "msg3": hexs(&m3),
        "handshakeHash": hexs(is.handshake_hash()),
        "sas": is.sas(),
        "deviceToHost1": hexs(&c1),
        "hostToDevice1": hexs(&c2),
        "deviceToHost2": hexs(&c3),
    });
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/remote-client/fixtures/crypto.json");
    let text = format!("{}\n", serde_json::to_string_pretty(&json).unwrap());
    if std::env::var("BURO_UPDATE_FIXTURES").is_ok() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
    } else {
        let disk: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(disk, json, "crypto fixture is stale");
    }
}
