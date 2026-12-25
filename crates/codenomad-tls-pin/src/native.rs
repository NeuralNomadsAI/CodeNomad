use std::sync::Arc;

use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, Error, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
    server::ParsedCertificate,
};
use sha2::{Digest, Sha256};

use crate::TlsPin;

const MISMATCH: Error = Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure);

impl TlsPin {
    pub fn client_config(&self) -> ClientConfig {
        let provider = rustls::crypto::ring::default_provider();
        let verifier = Verifier {
            pin: self.clone(),
            algorithms: provider.signature_verification_algorithms,
        };
        ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .expect("ring supports rustls default protocol versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth()
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The SHA-256 of a certificate's public key (SubjectPublicKeyInfo).
pub fn key_of(certificate: &CertificateDer<'_>) -> Option<String> {
    let parsed = ParsedCertificate::try_from(certificate).ok()?;
    Some(hex_digest(parsed.subject_public_key_info().as_ref()))
}

pub fn is_pin_mismatch(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut cause = Some(error);
    while let Some(error) = cause {
        if error.downcast_ref::<Error>() == Some(&MISMATCH) {
            return true;
        }
        // std::io::Error can forward source() past its wrapped rustls error.
        cause = error
            .downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::get_ref)
            .map(|inner| inner as &dyn std::error::Error)
            .or_else(|| error.source());
    }
    false
}

#[derive(Debug)]
struct Verifier {
    pin: TlsPin,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        _chain: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let key = key_of(leaf);
        if hex_digest(leaf.as_ref()) == self.pin.as_str() {
            // The pin names these bytes, so their key is the server's, whatever was recalled.
            if key.is_some() {
                *self.pin.known_key() = key;
            }
        } else if key.is_none() || key != self.pin.key() {
            return Err(MISMATCH);
        }
        Ok(ServerCertVerified::assertion())
    }

    // The fingerprint identifies the leaf or its key; these verify proof of possession of that key.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, sig, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, sig, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_matching_leaf_pin_and_detects_mismatch() {
        let leaf = CertificateDer::from(b"fixture-leaf-der".to_vec());
        let expected = TlsPin::try_from(format!("{:x}", Sha256::digest(leaf.as_ref()))).unwrap();
        let wrong = TlsPin::try_from("0".repeat(64)).unwrap();
        let algorithms = rustls::crypto::ring::default_provider().signature_verification_algorithms;
        let name = ServerName::try_from("127.0.0.1").unwrap();
        let now = UnixTime::now();

        let ok_verifier = Verifier {
            pin: expected.clone(),
            algorithms,
        };
        assert!(
            ok_verifier
                .verify_server_cert(&leaf, &[], &name, &[], now)
                .is_ok()
        );

        let bad_verifier = Verifier {
            pin: wrong,
            algorithms,
        };
        let err = bad_verifier
            .verify_server_cert(&leaf, &[], &name, &[], now)
            .unwrap_err();
        assert!(is_pin_mismatch(&err));
        let wrapped = std::io::Error::other(err);
        assert!(is_pin_mismatch(&wrapped));
        assert!(!is_pin_mismatch(&std::io::Error::other("other")));

        // Verify ring + rustls client config builds cleanly on the target platform.
        let _config = expected.client_config();
    }

    #[test]
    fn parses_valid_and_rejects_malformed_pairing_fragments() {
        let pin = "ab".repeat(32);
        let fragment = format!("abc123&tlsPin={pin}");
        let (code, parsed) = crate::pairing_fragment(&fragment).unwrap();
        assert_eq!(code, "abc123");
        assert_eq!(parsed.unwrap().as_str(), pin);
        assert_eq!(crate::pairing_fragment("abc123"), Some(("abc123", None)));
        assert!(crate::pairing_fragment("abc123&tlsPin=not-hex").is_none());
        assert!(
            crate::pairing_fragment(&format!("abc123&tlsPin={}", pin.to_uppercase())).is_none()
        );
    }
}
