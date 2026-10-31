//! Frames between a peer (host or device) and the BURO Relay.
//!
//! The relay authenticates each connection by a signature over a fresh
//! challenge and routes opaque `data` (Noise messages, base64) between a
//! host and its devices. It never sees an [`crate::Envelope`].

use serde::{Deserialize, Serialize};

/// Largest relay frame accepted (one Noise message of 64 KiB in base64,
/// plus the JSON around it).
pub const MAX_RELAY_FRAME_BYTES: usize = 96 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PeerRole {
    Host,
    Device,
}

impl PeerRole {
    pub fn as_str(self) -> &'static str {
        match self {
            PeerRole::Host => "host",
            PeerRole::Device => "device",
        }
    }

    /// Prefix of the ids the relay derives from public keys.
    pub fn id_prefix(self) -> &'static str {
        match self {
            PeerRole::Host => "h_",
            PeerRole::Device => "d_",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum RelayFrame {
    /// relay → peer, first frame of every connection.
    Challenge {
        nonce: String,
    },
    /// peer → relay. `public_key` is Ed25519 (base64); `signature` covers
    /// [`relay_auth_payload`]. A device names the host it wants.
    Auth {
        role: PeerRole,
        public_key: String,
        signature: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
    },
    /// relay → peer: authenticated as `id`.
    Ready {
        id: String,
    },
    /// relay → device: whether its host is connected.
    HostStatus {
        online: bool,
    },
    /// relay → host: a device connected / went away.
    PeerOpen {
        peer: String,
    },
    PeerClose {
        peer: String,
    },
    /// peer → relay. A host names the device; a device omits `peer`.
    Send {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        peer: Option<String>,
        data: String,
    },
    /// relay → peer. For a host, `peer` is the sending device.
    Data {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        peer: Option<String>,
        data: String,
    },
    /// host → relay: drop this device's connection now (revocation).
    Kick {
        peer: String,
    },
    Error {
        code: String,
        message: String,
    },
}

/// Bytes a peer signs to prove it holds the key behind its id.
pub fn relay_auth_payload(role: PeerRole, nonce: &str) -> Vec<u8> {
    format!("buro-relay-auth-v1\n{}\n{nonce}", role.as_str()).into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_shape() {
        let f = RelayFrame::Send {
            peer: Some("d_1".into()),
            data: "AA==".into(),
        };
        assert_eq!(
            serde_json::to_string(&f).unwrap(),
            r#"{"t":"send","peer":"d_1","data":"AA=="}"#
        );
        let a: RelayFrame = serde_json::from_str(
            r#"{"t":"auth","role":"device","publicKey":"k","signature":"s","hostId":"h_1"}"#,
        )
        .unwrap();
        assert!(matches!(
            a,
            RelayFrame::Auth {
                role: PeerRole::Device,
                host_id: Some(_),
                ..
            }
        ));
        assert_eq!(
            relay_auth_payload(PeerRole::Host, "n"),
            b"buro-relay-auth-v1\nhost\nn".to_vec()
        );
    }
}
