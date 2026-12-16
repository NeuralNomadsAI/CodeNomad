//! Fail-closed minisign Ed25519 verification (`ED` BLAKE2b-512 prehash + legacy `Ed`)
//! matching `crates/codenomad-desktop-updater/src/minisign.rs` and `scripts/rune/updater-artifacts.mjs`.

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use ring::signature::{ED25519, UnparsedPublicKey};

const UNTRUSTED_PREFIX: &str = "untrusted comment:";
const TRUSTED_PREFIX: &str = "trusted comment: ";
const PUBKEY_PACKET_LEN: usize = 42;
const SIG_PACKET_LEN: usize = 74;
const GLOBAL_SIG_LEN: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Algorithm {
    PrehashedBlake2b512,
    LegacyRawEd25519,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PublicKey {
    pub(super) key_id: [u8; 8],
    pub(super) public_bytes: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Signature {
    pub(super) algorithm: Algorithm,
    pub(super) key_id: [u8; 8],
    pub(super) data_signature: [u8; 64],
    pub(super) trusted_comment: String,
    pub(super) global_signature: [u8; 64],
}

impl PublicKey {
    pub(super) fn parse(encoded: &str) -> Result<Self, String> {
        let trimmed = encoded.trim();
        if trimmed.is_empty() {
            return Err("updater public key is empty".into());
        }
        let text = if trimmed.starts_with(UNTRUSTED_PREFIX) {
            trimmed.to_owned()
        } else {
            let raw = BASE64.decode(trimmed).map_err(|_| "updater public key outer base64 decoding failed")?;
            String::from_utf8(raw).map_err(|_| "updater public key is not valid UTF-8")?
        };
        let lines = split_lines(&text);
        if lines.len() != 2 || !lines[0].starts_with(UNTRUSTED_PREFIX) {
            return Err("invalid minisign public key format".into());
        }
        let packet = BASE64.decode(lines[1].trim()).map_err(|_| "updater public key packet base64 decoding failed")?;
        if packet.len() != PUBKEY_PACKET_LEN || &packet[0..2] != b"Ed" {
            return Err("invalid minisign Ed25519 public key packet".into());
        }
        let mut key_id = [0u8; 8];
        key_id.copy_from_slice(&packet[2..10]);
        let mut public_bytes = [0u8; 32];
        public_bytes.copy_from_slice(&packet[10..42]);
        Ok(Self { key_id, public_bytes })
    }
}

impl Signature {
    pub(super) fn parse(encoded: &str) -> Result<Self, String> {
        let trimmed = encoded.trim();
        if trimmed.is_empty() {
            return Err("minisign signature is empty".into());
        }
        let text = if trimmed.starts_with(UNTRUSTED_PREFIX) {
            trimmed.to_owned()
        } else {
            let raw = BASE64.decode(trimmed).map_err(|_| "minisign signature outer base64 decoding failed")?;
            String::from_utf8(raw).map_err(|_| "minisign signature is not valid UTF-8")?
        };
        let lines = split_lines(&text);
        if lines.len() != 4 || !lines[0].starts_with(UNTRUSTED_PREFIX) {
            return Err("invalid minisign signature format".into());
        }
        let packet = BASE64.decode(lines[1].trim()).map_err(|_| "minisign signature packet base64 decoding failed")?;
        if packet.len() != SIG_PACKET_LEN {
            return Err("invalid minisign signature packet length".into());
        }
        let algorithm = match &packet[0..2] {
            b"ED" => Algorithm::PrehashedBlake2b512,
            b"Ed" => Algorithm::LegacyRawEd25519,
            _ => return Err("unsupported minisign signature algorithm".into()),
        };
        let mut key_id = [0u8; 8];
        key_id.copy_from_slice(&packet[2..10]);
        let mut data_signature = [0u8; 64];
        data_signature.copy_from_slice(&packet[10..74]);
        let trusted_comment =
            lines[2].strip_prefix(TRUSTED_PREFIX).ok_or_else(|| "missing trusted comment line".to_owned())?;
        let global_raw = BASE64.decode(lines[3].trim()).map_err(|_| "minisign global signature base64 failed")?;
        if global_raw.len() != GLOBAL_SIG_LEN {
            return Err("invalid minisign global signature length".into());
        }
        let mut global_signature = [0u8; 64];
        global_signature.copy_from_slice(&global_raw);
        Ok(Self { algorithm, key_id, data_signature, trusted_comment: trusted_comment.to_owned(), global_signature })
    }

    pub(super) fn check_header(&self, pubkey: &PublicKey, expected_version: &str) -> Result<(), String> {
        if self.key_id != pubkey.key_id {
            return Err("signing key ID does not match pinned public key".into());
        }
        self.verify_trusted_comment(pubkey)?;
        let signed = trusted_comment_version(&self.trusted_comment)?;
        if signed != Some(expected_version) {
            return Err(format!("signed version mismatch: expected '{expected_version}', got {signed:?}"));
        }
        Ok(())
    }

    pub(super) fn verify_bytes(&self, pubkey: &PublicKey, bytes: &[u8], expected_version: &str) -> Result<(), String> {
        self.check_header(pubkey, expected_version)?;
        let verifier = UnparsedPublicKey::new(&ED25519, &pubkey.public_bytes);
        match self.algorithm {
            Algorithm::PrehashedBlake2b512 => {
                let mut hasher = Blake2b512::new();
                hasher.update(bytes);
                let digest = hasher.finalize();
                verifier
                    .verify(&digest, &self.data_signature)
                    .map_err(|_| "artifact Ed25519 signature verification failed".to_owned())
            }
            Algorithm::LegacyRawEd25519 => verifier
                .verify(bytes, &self.data_signature)
                .map_err(|_| "artifact Ed25519 signature verification failed".to_owned()),
        }
    }

    fn verify_trusted_comment(&self, pubkey: &PublicKey) -> Result<(), String> {
        let mut message = Vec::with_capacity(self.data_signature.len() + self.trusted_comment.len());
        message.extend_from_slice(&self.data_signature);
        message.extend_from_slice(self.trusted_comment.as_bytes());
        UnparsedPublicKey::new(&ED25519, &pubkey.public_bytes)
            .verify(&message, &self.global_signature)
            .map_err(|_| "trusted comment Ed25519 verification failed".to_owned())
    }
}

fn split_lines(text: &str) -> Vec<&str> {
    let stripped = text.trim_end_matches(['\r', '\n']);
    stripped.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).filter(|line| !line.is_empty()).collect()
}

fn trusted_comment_version(comment: &str) -> Result<Option<&str>, String> {
    let mut found = None;
    for token in comment.split('\t') {
        if let Some(version) = token.strip_prefix("version:") {
            let trimmed = version.trim();
            if trimmed.is_empty() || found.is_some() {
                return Err("malformed version tag in trusted comment".into());
            }
            found = Some(trimmed);
        }
    }
    Ok(found)
}

/// Pure-Rust RFC 7693 unkeyed BLAKE2b-512 streaming hasher (matches minisign `ED` prehash).
pub(super) struct Blake2b512 {
    h: [u64; 8],
    t: u128,
    buf: [u8; 128],
    buf_len: usize,
}

const BLAKE2B_IV: [u64; 8] = [
    0x6a09e667f3bcc908,
    0xbb67ae8584caa73b,
    0x3c6ef372fe94f82b,
    0xa54ff53a5f1d36f1,
    0x510e527fade682d1,
    0x9b05688c2b3e6c1f,
    0x1f83d9abfb41bd6b,
    0x5be0cd19137e2179,
];

const SIGMA: [[usize; 16]; 12] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
];

impl Blake2b512 {
    pub(super) fn new() -> Self {
        let mut h = BLAKE2B_IV;
        h[0] ^= 0x0101_0040;
        Self { h, t: 0, buf: [0u8; 128], buf_len: 0 }
    }

    pub(super) fn update(&mut self, mut input: &[u8]) {
        if self.buf_len > 0 && self.buf_len + input.len() > 128 {
            let take = 128 - self.buf_len;
            self.buf[self.buf_len..].copy_from_slice(&input[..take]);
            self.t += 128;
            let block = self.buf;
            self.compress(&block, false);
            self.buf_len = 0;
            input = &input[take..];
        }
        while input.len() > 128 {
            let mut block = [0u8; 128];
            block.copy_from_slice(&input[..128]);
            self.t += 128;
            self.compress(&block, false);
            input = &input[128..];
        }
        if !input.is_empty() {
            self.buf[self.buf_len..self.buf_len + input.len()].copy_from_slice(input);
            self.buf_len += input.len();
        }
    }

    pub(super) fn finalize(mut self) -> [u8; 64] {
        self.t += self.buf_len as u128;
        for byte in &mut self.buf[self.buf_len..] {
            *byte = 0;
        }
        let block = self.buf;
        self.compress(&block, true);
        let mut out = [0u8; 64];
        for (i, word) in self.h.iter().enumerate() {
            out[i * 8..(i + 1) * 8].copy_from_slice(&word.to_le_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 128], last: bool) {
        let mut m = [0u64; 16];
        for (i, slot) in m.iter_mut().enumerate() {
            *slot = u64::from_le_bytes(block[i * 8..(i + 1) * 8].try_into().unwrap());
        }
        let mut v = [0u64; 16];
        v[..8].copy_from_slice(&self.h);
        v[8..].copy_from_slice(&BLAKE2B_IV);
        v[12] ^= self.t as u64;
        v[13] ^= (self.t >> 64) as u64;
        if last {
            v[14] = !v[14];
        }
        for round in SIGMA {
            mix(&mut v, 0, 4, 8, 12, m[round[0]], m[round[1]]);
            mix(&mut v, 1, 5, 9, 13, m[round[2]], m[round[3]]);
            mix(&mut v, 2, 6, 10, 14, m[round[4]], m[round[5]]);
            mix(&mut v, 3, 7, 11, 15, m[round[6]], m[round[7]]);
            mix(&mut v, 0, 5, 10, 15, m[round[8]], m[round[9]]);
            mix(&mut v, 1, 6, 11, 12, m[round[10]], m[round[11]]);
            mix(&mut v, 2, 7, 8, 13, m[round[12]], m[round[13]]);
            mix(&mut v, 3, 4, 9, 14, m[round[14]], m[round[15]]);
        }
        for i in 0..8 {
            self.h[i] ^= v[i] ^ v[i + 8];
        }
    }
}

#[inline]
fn mix(v: &mut [u64; 16], a: usize, b: usize, c: usize, d: usize, x: u64, y: u64) {
    v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
    v[d] = (v[d] ^ v[a]).rotate_right(32);
    v[c] = v[c].wrapping_add(v[d]);
    v[b] = (v[b] ^ v[c]).rotate_right(24);
    v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
    v[d] = (v[d] ^ v[a]).rotate_right(16);
    v[c] = v[c].wrapping_add(v[d]);
    v[b] = (v[b] ^ v[c]).rotate_right(63);
}
