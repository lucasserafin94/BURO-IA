//! Pairing link (shown as a QR code on the computer) and the payloads
//! carried inside the Noise XX handshake.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};

pub const PAIRING_LINK_PREFIX: &str = "buro://pair?d=";

/// Everything a phone needs to reach and recognise this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingLink {
    pub v: u16,
    /// `wss://…` (or `ws://` on a local network for testing).
    pub relay_url: String,
    pub host_id: String,
    /// Host's Noise static key (X25519, base64). The phone refuses a
    /// handshake with any other key.
    pub host_key: String,
    /// One-time secret, valid for a few minutes.
    pub token: String,
    pub host_name: String,
}

impl PairingLink {
    pub fn to_uri(&self) -> String {
        let json = serde_json::to_vec(self).unwrap_or_default();
        format!("{PAIRING_LINK_PREFIX}{}", URL_SAFE_NO_PAD.encode(json))
    }

    pub fn parse(uri: &str) -> Option<Self> {
        let data = uri.trim().strip_prefix(PAIRING_LINK_PREFIX)?;
        let bytes = URL_SAFE_NO_PAD.decode(data).ok()?;
        serde_json::from_slice(&bytes).ok()
    }
}

/// Handshake message 2 payload (host → device, encrypted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostHandshake {
    pub host_id: String,
    pub host_name: String,
}

/// Handshake message 3 payload (device → host, encrypted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "mode",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum DeviceHandshake {
    /// First contact, with the token from the QR code.
    Pair {
        token: String,
        device_name: String,
        /// Device Ed25519 key (base64): relay identity and approval signatures.
        sign_key: String,
    },
    /// An already paired device reconnecting.
    Session { sign_key: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_roundtrip() {
        let l = PairingLink {
            v: 1,
            relay_url: "wss://relay.example".into(),
            host_id: "h_ab".into(),
            host_key: "a2V5".into(),
            token: "t0k".into(),
            host_name: "PC do Lucas".into(),
        };
        let uri = l.to_uri();
        // Same string in packages/protocol/src/protocol.test.ts.
        assert_eq!(uri, "buro://pair?d=eyJ2IjoxLCJyZWxheVVybCI6IndzczovL3JlbGF5LmV4YW1wbGUiLCJob3N0SWQiOiJoX2FiIiwiaG9zdEtleSI6ImEyVjUiLCJ0b2tlbiI6InQwayIsImhvc3ROYW1lIjoiUEMgZG8gTHVjYXMifQ");
        assert_eq!(PairingLink::parse(&uri), Some(l));
        assert_eq!(PairingLink::parse("buro://pair?d=!!"), None);
    }

    #[test]
    fn device_handshake_shape() {
        let d = DeviceHandshake::Session {
            sign_key: "k".into(),
        };
        assert_eq!(
            serde_json::to_string(&d).unwrap(),
            r#"{"mode":"session","signKey":"k"}"#
        );
    }
}
