//! Pure-`ring` Web Push cryptography: VAPID ES256 JWTs (RFC 8292) and `aes128gcm`
//! content encryption (RFC 8291 / RFC 8188) with zero extra Cargo dependencies.
use base64::{
    Engine,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use ring::{
    aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    agreement::{self, ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey},
    hkdf::{HKDF_SHA256, KeyType, Salt},
    rand::{SecureRandom, SystemRandom},
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use serde_json::json;

pub const VAPID_SUBJECT: &str = "https://github.com/NeuralNomadsAI/CodeNomad";
const VAPID_TTL_SECS: u64 = 12 * 60 * 60;
const RECORD_SIZE: u32 = 4096;
const MAX_PLAINTEXT_BYTES: usize = 3072;

struct Len(usize);
impl KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

pub struct VapidKeyPair {
    pkcs8_der: Vec<u8>,
    keypair: EcdsaKeyPair,
}

impl VapidKeyPair {
    pub fn generate() -> Result<Self, &'static str> {
        let rng = SystemRandom::new();
        let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
            .map_err(|_| "failed to generate VAPID P-256 keypair")?;
        Self::from_pkcs8_der(doc.as_ref().to_vec())
    }

    pub fn from_pkcs8_b64u(raw: &str) -> Result<Self, &'static str> {
        let der = decode_b64u(raw)?;
        Self::from_pkcs8_der(der)
    }

    fn from_pkcs8_der(pkcs8_der: Vec<u8>) -> Result<Self, &'static str> {
        let rng = SystemRandom::new();
        let keypair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &pkcs8_der, &rng)
            .map_err(|_| "invalid VAPID PKCS#8 key")?;
        if keypair.public_key().as_ref().len() != 65 || keypair.public_key().as_ref()[0] != 0x04 {
            return Err("unexpected VAPID P-256 public key encoding");
        }
        Ok(Self { pkcs8_der, keypair })
    }

    pub fn pkcs8_b64u(&self) -> String {
        URL_SAFE_NO_PAD.encode(&self.pkcs8_der)
    }

    pub fn public_key_b64u(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.keypair.public_key().as_ref())
    }

    /// Produces an RFC 8292 `Authorization` header (`vapid t=<jwt>, k=<pub>`).
    pub fn authorization_header(&self, audience_origin: &str, now_secs: u64) -> Result<String, &'static str> {
        let header_json = r#"{"typ":"JWT","alg":"ES256"}"#;
        let claims = json!({
            "aud": audience_origin,
            "exp": now_secs.saturating_add(VAPID_TTL_SECS),
            "sub": VAPID_SUBJECT,
        })
        .to_string();
        let signing_input =
            format!("{}.{}", URL_SAFE_NO_PAD.encode(header_json.as_bytes()), URL_SAFE_NO_PAD.encode(claims.as_bytes()));
        let rng = SystemRandom::new();
        let sig = self.keypair.sign(&rng, signing_input.as_bytes()).map_err(|_| "failed to sign VAPID JWT")?;
        let token = format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(sig.as_ref()));
        Ok(format!("vapid t={token}, k={}", self.public_key_b64u()))
    }
}

pub fn decode_b64u(raw: &str) -> Result<Vec<u8>, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return Err("invalid base64url length");
    }
    URL_SAFE_NO_PAD.decode(trimmed).or_else(|_| URL_SAFE.decode(trimmed)).map_err(|_| "invalid base64url encoding")
}

/// Validates subscriber Web Push keys (`p256dh`: 65-byte uncompressed valid P-256 point,
/// `auth`: 16-byte authentication secret).
pub fn validate_subscription_keys(p256dh_b64u: &str, auth_b64u: &str) -> Result<([u8; 65], [u8; 16]), &'static str> {
    let pub_bytes = decode_b64u(p256dh_b64u)?;
    if pub_bytes.len() != 65 || pub_bytes[0] != 0x04 {
        return Err("p256dh must be a 65-byte uncompressed P-256 public key");
    }
    let auth_bytes = decode_b64u(auth_b64u)?;
    if auth_bytes.len() != 16 {
        return Err("auth secret must be 16 bytes");
    }
    let mut p256dh = [0u8; 65];
    p256dh.copy_from_slice(&pub_bytes);
    let mut auth = [0u8; 16];
    auth.copy_from_slice(&auth_bytes);

    // Verify the point actually lies on P-256 via a throwaway ephemeral ECDH check.
    let rng = SystemRandom::new();
    let probe = EphemeralPrivateKey::generate(&ECDH_P256, &rng).map_err(|_| "ECDH unavailable")?;
    agreement::agree_ephemeral(probe, &UnparsedPublicKey::new(&ECDH_P256, &p256dh), |_| ())
        .map_err(|_| "p256dh is not a valid P-256 curve point")?;
    Ok((p256dh, auth))
}

/// Encrypts `plaintext` according to RFC 8291 (`aes128gcm` content coding) and RFC 8188.
pub fn encrypt_aes128gcm(
    plaintext: &[u8],
    subscriber_p256dh: &[u8; 65],
    subscriber_auth: &[u8; 16],
) -> Result<Vec<u8>, &'static str> {
    if plaintext.is_empty() || plaintext.len() > MAX_PLAINTEXT_BYTES {
        return Err("push plaintext exceeds RFC 8291 bound");
    }
    let rng = SystemRandom::new();
    let mut salt = [0u8; 16];
    rng.fill(&mut salt).map_err(|_| "random entropy unavailable")?;

    let eph_priv = EphemeralPrivateKey::generate(&ECDH_P256, &rng).map_err(|_| "failed to generate ephemeral key")?;
    let eph_pub_obj = eph_priv.compute_public_key().map_err(|_| "failed to compute ephemeral public key")?;
    let eph_pub = eph_pub_obj.as_ref();
    if eph_pub.len() != 65 || eph_pub[0] != 0x04 {
        return Err("unexpected ephemeral public key length");
    }

    let (cek, nonce_bytes) =
        agreement::agree_ephemeral(eph_priv, &UnparsedPublicKey::new(&ECDH_P256, subscriber_p256dh), |shared_secret| {
            let prk_key = Salt::new(HKDF_SHA256, subscriber_auth).extract(shared_secret);
            let mut key_info = Vec::with_capacity(14 + 65 + 65);
            key_info.extend_from_slice(b"WebPush: info\0");
            key_info.extend_from_slice(subscriber_p256dh);
            key_info.extend_from_slice(eph_pub);
            let mut ikm = [0u8; 32];
            prk_key.expand(&[&key_info], Len(32)).and_then(|okm| okm.fill(&mut ikm)).map_err(|_| ())?;

            let prk = Salt::new(HKDF_SHA256, &salt).extract(&ikm);
            let mut cek = [0u8; 16];
            let mut nonce = [0u8; 12];
            prk.expand(&[b"Content-Encoding: aes128gcm\0"], Len(16))
                .and_then(|okm| okm.fill(&mut cek))
                .map_err(|_| ())?;
            prk.expand(&[b"Content-Encoding: nonce\0"], Len(12))
                .and_then(|okm| okm.fill(&mut nonce))
                .map_err(|_| ())?;
            Ok::<_, ()>((cek, nonce))
        })
        .map_err(|_| "ECDH agreement failed")?
        .map_err(|_| "HKDF key derivation failed")?;

    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek).map_err(|_| "invalid AES-128-GCM key")?);
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let mut record = Vec::with_capacity(plaintext.len() + 1 + 16);
    record.extend_from_slice(plaintext);
    record.push(0x02); // RFC 8188 final record delimiter
    key.seal_in_place_append_tag(nonce, Aad::empty(), &mut record).map_err(|_| "AES-128-GCM encryption failed")?;

    // RFC 8188 header: salt (16) || rs (4) || idlen (1 = 65) || keyid (65) || ciphertext
    let mut out = Vec::with_capacity(16 + 4 + 1 + 65 + record.len());
    out.extend_from_slice(&salt);
    out.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    out.push(65u8);
    out.extend_from_slice(eph_pub);
    out.extend_from_slice(&record);
    Ok(out)
}

pub fn random_token_b64u(bytes: usize) -> Result<String, &'static str> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|_| "random entropy unavailable")?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey as SigUnparsed};

    #[test]
    fn vapid_jwt_signature_verifies_against_exported_public_key() {
        let kp = VapidKeyPair::generate().unwrap();
        let reloaded = VapidKeyPair::from_pkcs8_b64u(&kp.pkcs8_b64u()).unwrap();
        assert_eq!(kp.public_key_b64u(), reloaded.public_key_b64u());

        let auth = reloaded.authorization_header("https://fcm.googleapis.com", 1_700_000_000).unwrap();
        let rest = auth.strip_prefix("vapid t=").unwrap();
        let (jwt, pub_b64) = rest.split_once(", k=").unwrap();
        assert_eq!(pub_b64, reloaded.public_key_b64u());

        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);
        let signing_input = format!("{}.{}", parts[0], parts[1]);
        let sig = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
        let pub_bytes = URL_SAFE_NO_PAD.decode(pub_b64).unwrap();
        SigUnparsed::new(&ECDSA_P256_SHA256_FIXED, &pub_bytes)
            .verify(signing_input.as_bytes(), &sig)
            .expect("VAPID ES256 signature must verify");
    }

    #[test]
    fn rfc8291_aes128gcm_round_trip_decrypts_with_subscriber_private_key() {
        let rng = SystemRandom::new();
        let sub_priv = EphemeralPrivateKey::generate(&ECDH_P256, &rng).unwrap();
        let sub_pub_obj = sub_priv.compute_public_key().unwrap();
        let mut sub_pub = [0u8; 65];
        sub_pub.copy_from_slice(sub_pub_obj.as_ref());
        let mut auth = [0u8; 16];
        rng.fill(&mut auth).unwrap();

        let (v_pub, v_auth) =
            validate_subscription_keys(&URL_SAFE_NO_PAD.encode(sub_pub), &URL_SAFE_NO_PAD.encode(auth)).unwrap();
        assert_eq!(v_pub, sub_pub);
        assert_eq!(v_auth, auth);

        let plaintext = br#"{"v":1,"kind":"direct_message","routeToken":"tok_123"}"#;
        let body = encrypt_aes128gcm(plaintext, &sub_pub, &auth).unwrap();
        assert!(body.len() > 86 + plaintext.len());

        // Parse RFC 8188 header and decrypt with subscriber's private key.
        let salt = &body[0..16];
        assert_eq!(u32::from_be_bytes(body[16..20].try_into().unwrap()), RECORD_SIZE);
        assert_eq!(body[20], 65);
        let as_pub = &body[21..86];
        let mut ciphertext = body[86..].to_vec();

        let (cek, nonce_bytes) =
            agreement::agree_ephemeral(sub_priv, &UnparsedPublicKey::new(&ECDH_P256, as_pub), |shared_secret| {
                let prk_key = Salt::new(HKDF_SHA256, &auth).extract(shared_secret);
                let mut key_info = Vec::with_capacity(14 + 65 + 65);
                key_info.extend_from_slice(b"WebPush: info\0");
                key_info.extend_from_slice(&sub_pub);
                key_info.extend_from_slice(as_pub);
                let mut ikm = [0u8; 32];
                prk_key.expand(&[&key_info], Len(32)).unwrap().fill(&mut ikm).unwrap();
                let prk = Salt::new(HKDF_SHA256, salt).extract(&ikm);
                let mut cek = [0u8; 16];
                let mut nonce = [0u8; 12];
                prk.expand(&[b"Content-Encoding: aes128gcm\0"], Len(16)).unwrap().fill(&mut cek).unwrap();
                prk.expand(&[b"Content-Encoding: nonce\0"], Len(12)).unwrap().fill(&mut nonce).unwrap();
                (cek, nonce)
            })
            .unwrap();

        let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek).unwrap());
        let decrypted =
            key.open_in_place(Nonce::assume_unique_for_key(nonce_bytes), Aad::empty(), &mut ciphertext).unwrap();
        assert_eq!(decrypted.last(), Some(&0x02));
        assert_eq!(&decrypted[..decrypted.len() - 1], plaintext);
    }

    #[test]
    fn invalid_subscription_keys_are_rejected() {
        let bad_point = URL_SAFE_NO_PAD.encode([0x04u8; 65]);
        let good_auth = URL_SAFE_NO_PAD.encode([0x11u8; 16]);
        assert!(validate_subscription_keys(&bad_point, &good_auth).is_err());
        assert!(validate_subscription_keys(&URL_SAFE_NO_PAD.encode([0x02u8; 33]), &good_auth).is_err());
        assert!(validate_subscription_keys(&bad_point, &URL_SAFE_NO_PAD.encode([0x11u8; 8])).is_err());
    }
}
