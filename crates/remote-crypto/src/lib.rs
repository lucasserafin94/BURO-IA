//! Cryptography for BURO Remote.
//!
//! - **Identity**: each side has an Ed25519 key (relay authentication,
//!   approval signatures) and an X25519 key (Noise static key).
//! - **Session**: `Noise_XX_25519_ChaChaPoly_SHA256` via `snow`. The
//!   mobile app implements the same pattern over `@noble/*`; the fixture
//!   test below pins both to the same bytes.
//! - **SAS**: a 6-digit code derived from the handshake hash, shown on
//!   both screens during pairing (a man in the middle gets other codes).
//!
//! Nothing here is a home-made algorithm: these are standard constructions
//! over audited primitives.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub const NOISE_PARAMS: &str = "Noise_XX_25519_ChaChaPoly_SHA256";
pub const NOISE_PROLOGUE: &[u8] = b"buro-remote-v1";
/// Largest Noise message.
pub const NOISE_MAX_MESSAGE: usize = 65535;
/// Plaintext bytes per transport message (1 flag byte + 16 tag bytes fit).
pub const CHUNK_BYTES: usize = 60_000;
/// Largest reassembled plaintext (an envelope).
pub const MAX_PLAINTEXT: usize = 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("invalid key material")]
    InvalidKey,
    #[error("random source unavailable")]
    Random,
    #[error("noise: {0}")]
    Noise(String),
    #[error("handshake is not finished")]
    NotReady,
    #[error("message too large")]
    TooLarge,
    #[error("malformed frame")]
    Malformed,
}

impl From<snow::Error> for CryptoError {
    fn from(e: snow::Error) -> Self {
        CryptoError::Noise(e.to_string())
    }
}

pub type CryptoResult<T> = Result<T, CryptoError>;

pub fn random_bytes<const N: usize>() -> CryptoResult<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|_| CryptoError::Random)?;
    Ok(b)
}

/// URL-safe random token (pairing secrets, nonces).
pub fn random_token() -> CryptoResult<String> {
    Ok(hex::encode(random_bytes::<16>()?))
}

pub fn b64(bytes: &[u8]) -> String {
    B64.encode(bytes)
}

pub fn unb64(s: &str) -> CryptoResult<Vec<u8>> {
    B64.decode(s).map_err(|_| CryptoError::InvalidKey)
}

fn key32(s: &str) -> CryptoResult<[u8; 32]> {
    unb64(s)?.try_into().map_err(|_| CryptoError::InvalidKey)
}

/// Relay id of a peer: role prefix + first 128 bits of SHA-256 of its
/// Ed25519 public key, in hex. The relay derives it, so it can't be faked.
pub fn peer_id(prefix: &str, sign_public: &[u8; 32]) -> String {
    let d = Sha256::digest(sign_public);
    format!("{prefix}{}", hex::encode(&d[..16]))
}

/// Verifies an Ed25519 signature given base64 key and signature.
pub fn verify(public_b64: &str, message: &[u8], signature_b64: &str) -> bool {
    let (Ok(k), Ok(sig)) = (key32(public_b64), unb64(signature_b64)) else {
        return false;
    };
    let Ok(vk) = VerifyingKey::from_bytes(&k) else {
        return false;
    };
    let Ok(sig) = Signature::from_slice(&sig) else {
        return false;
    };
    vk.verify_strict(message, &sig).is_ok() && vk.verify(message, &sig).is_ok()
}

/// 6-digit short authentication string from a Noise handshake hash.
pub fn sas_code(handshake_hash: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(b"buro-sas-v1");
    h.update(handshake_hash);
    let d = h.finalize();
    let n = u32::from_be_bytes([d[0], d[1], d[2], d[3]]) % 1_000_000;
    format!("{n:06}")
}

/// Long-term keys of a host or a device.
pub struct Identity {
    sign: SigningKey,
    noise_secret: Zeroizing<[u8; 32]>,
    noise_public: [u8; 32],
}

impl Identity {
    pub fn generate() -> CryptoResult<Self> {
        let mut secret = Zeroizing::new([0u8; 64]);
        getrandom::fill(secret.as_mut_slice()).map_err(|_| CryptoError::Random)?;
        Self::from_secret(secret.as_slice())
    }

    /// 64 bytes: Ed25519 seed ‖ X25519 secret.
    pub fn from_secret(secret: &[u8]) -> CryptoResult<Self> {
        if secret.len() != 64 {
            return Err(CryptoError::InvalidKey);
        }
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&secret[..32]);
        let sign = SigningKey::from_bytes(&seed);
        seed.fill(0);
        let mut noise_secret = Zeroizing::new([0u8; 32]);
        noise_secret.copy_from_slice(&secret[32..]);
        let noise_public = x25519_public(&noise_secret)?;
        Ok(Self {
            sign,
            noise_secret,
            noise_public,
        })
    }

    pub fn to_secret(&self) -> Zeroizing<Vec<u8>> {
        let mut v = Zeroizing::new(Vec::with_capacity(64));
        v.extend_from_slice(&self.sign.to_bytes());
        v.extend_from_slice(self.noise_secret.as_slice());
        v
    }

    pub fn sign_public(&self) -> [u8; 32] {
        self.sign.verifying_key().to_bytes()
    }

    pub fn sign_public_b64(&self) -> String {
        b64(&self.sign_public())
    }

    pub fn noise_public_b64(&self) -> String {
        b64(&self.noise_public)
    }

    pub fn noise_public(&self) -> [u8; 32] {
        self.noise_public
    }

    pub fn id(&self, prefix: &str) -> String {
        peer_id(prefix, &self.sign_public())
    }

    pub fn sign_b64(&self, message: &[u8]) -> String {
        b64(&self.sign.sign(message).to_bytes())
    }

    /// Noise responder (the host side of XX).
    pub fn responder(&self) -> CryptoResult<Handshake> {
        Handshake::new(false, self.noise_secret.as_slice(), None)
    }

    /// Noise initiator (the device side of XX).
    pub fn initiator(&self) -> CryptoResult<Handshake> {
        Handshake::new(true, self.noise_secret.as_slice(), None)
    }
}

fn x25519_public(secret: &[u8; 32]) -> CryptoResult<[u8; 32]> {
    let s = x25519_dalek::StaticSecret::from(*secret);
    Ok(x25519_dalek::PublicKey::from(&s).to_bytes())
}

fn params() -> CryptoResult<snow::params::NoiseParams> {
    NOISE_PARAMS.parse().map_err(CryptoError::from)
}

/// One side of an XX handshake in progress.
pub struct Handshake {
    state: snow::HandshakeState,
}

impl Handshake {
    fn new(initiator: bool, secret: &[u8], fixed_ephemeral: Option<&[u8]>) -> CryptoResult<Self> {
        let mut b = snow::Builder::new(params()?)
            .local_private_key(secret)?
            .prologue(NOISE_PROLOGUE)?;
        if let Some(e) = fixed_ephemeral {
            b = b.fixed_ephemeral_key_for_testing_only(e);
        }
        let state = if initiator {
            b.build_initiator()?
        } else {
            b.build_responder()?
        };
        Ok(Self { state })
    }

    /// Test-only constructor with fixed keys (interop fixtures).
    #[doc(hidden)]
    pub fn with_fixed_keys(
        initiator: bool,
        static_secret: &[u8],
        ephemeral_secret: &[u8],
    ) -> CryptoResult<Self> {
        Self::new(initiator, static_secret, Some(ephemeral_secret))
    }

    pub fn write(&mut self, payload: &[u8]) -> CryptoResult<Vec<u8>> {
        let mut buf = vec![0u8; NOISE_MAX_MESSAGE];
        let n = self.state.write_message(payload, &mut buf)?;
        buf.truncate(n);
        Ok(buf)
    }

    pub fn read(&mut self, message: &[u8]) -> CryptoResult<Vec<u8>> {
        let mut buf = vec![0u8; NOISE_MAX_MESSAGE];
        let n = self.state.read_message(message, &mut buf)?;
        buf.truncate(n);
        Ok(buf)
    }

    pub fn is_finished(&self) -> bool {
        self.state.is_handshake_finished()
    }

    /// The peer's Noise static key, once received.
    pub fn remote_static(&self) -> Option<[u8; 32]> {
        self.state.get_remote_static()?.try_into().ok()
    }

    pub fn into_session(self) -> CryptoResult<Session> {
        if !self.state.is_handshake_finished() {
            return Err(CryptoError::NotReady);
        }
        let hash = self.state.get_handshake_hash().to_vec();
        let remote_static = self.remote_static().ok_or(CryptoError::NotReady)?;
        let transport = self.state.into_transport_mode()?;
        Ok(Session {
            transport,
            hash,
            remote_static,
            partial: Vec::new(),
        })
    }
}

/// Encrypted transport after the handshake. Messages larger than one Noise
/// frame are split: each plaintext chunk starts with a flag byte (1 = more
/// follows, 0 = last).
pub struct Session {
    transport: snow::TransportState,
    hash: Vec<u8>,
    remote_static: [u8; 32],
    partial: Vec<u8>,
}

impl Session {
    pub fn handshake_hash(&self) -> &[u8] {
        &self.hash
    }

    pub fn remote_static(&self) -> [u8; 32] {
        self.remote_static
    }

    pub fn sas(&self) -> String {
        sas_code(&self.hash)
    }

    pub fn encrypt(&mut self, plaintext: &[u8]) -> CryptoResult<Vec<Vec<u8>>> {
        if plaintext.len() > MAX_PLAINTEXT {
            return Err(CryptoError::TooLarge);
        }
        let mut out = Vec::new();
        let chunks: Vec<&[u8]> = if plaintext.is_empty() {
            vec![&[]]
        } else {
            plaintext.chunks(CHUNK_BYTES).collect()
        };
        let last = chunks.len() - 1;
        for (i, c) in chunks.into_iter().enumerate() {
            let mut p = Vec::with_capacity(c.len() + 1);
            p.push(u8::from(i != last));
            p.extend_from_slice(c);
            let mut buf = vec![0u8; p.len() + 16];
            let n = self.transport.write_message(&p, &mut buf)?;
            buf.truncate(n);
            out.push(buf);
        }
        Ok(out)
    }

    /// Returns a whole message when its last chunk arrives.
    pub fn decrypt(&mut self, frame: &[u8]) -> CryptoResult<Option<Vec<u8>>> {
        if frame.len() > NOISE_MAX_MESSAGE {
            return Err(CryptoError::TooLarge);
        }
        let mut buf = vec![0u8; frame.len()];
        let n = self.transport.read_message(frame, &mut buf)?;
        let (flag, body) = buf[..n].split_first().ok_or(CryptoError::Malformed)?;
        if self.partial.len() + body.len() > MAX_PLAINTEXT {
            self.partial.clear();
            return Err(CryptoError::TooLarge);
        }
        self.partial.extend_from_slice(body);
        match flag {
            0 => Ok(Some(std::mem::take(&mut self.partial))),
            1 => Ok(None),
            _ => Err(CryptoError::Malformed),
        }
    }
}

#[cfg(test)]
mod tests;
