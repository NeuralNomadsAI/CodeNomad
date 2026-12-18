use super::*;

#[test]
fn admission_review_first_relay_meta_supplies_server_platform() {
    crate::settings::servers::tests::with_admitted_profile(None, async |remote| {
        assert_eq!(remote.client.server_platform().as_deref(), Some("macos"));
        let (generation, seq, _) = remote.client.begin_meta_probe();
        assert!(remote.client.revoke_server_attestation_at(generation, seq));
        assert_eq!(remote.client.server_platform(), None);
    });
}

#[test]
fn admission_review_direct_401_is_distinct_from_a_stream_drop_and_tls_failure() {
    use crate::settings::servers::RemoteAdmissionError;

    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let response = hyper::Response::builder().status(401).body("").unwrap();
    let error = reqwest::Response::from(response)
        .error_for_status()
        .unwrap_err();
    let error = error.into();
    assert!(terminal_auth_failure(&backend, &error));
    assert!(
        terminal_admission_failure(&backend, &error),
        "HTTP has no pairing recovery"
    );
    let direct = Backend::unauthenticated("https://localhost/").unwrap();
    assert!(!terminal_admission_failure(&direct, &error));
    assert!(terminal_auth_failure(&direct, &error), "native HTTPS");
    assert!(!terminal_auth_failure(
        &backend,
        &"event stream ended".into()
    ));
    assert!(!backend.client.tls_pin_mismatch());
    assert!(terminal_auth_failure(
        &backend,
        &RemoteAdmissionError::PinMismatch.into()
    ));
    assert!(backend.client.tls_pin_mismatch());
}

#[test]
fn admission_review_relay_reattestation_401_requires_authentication() {
    use crate::settings::servers::{
        RemoteAdmissionError, relay_error, tests::with_admitted_profile,
    };

    with_admitted_profile(Some("401 Unauthorized"), async |remote| {
        for other in [
            RemoteAdmissionError::Unreachable,
            RemoteAdmissionError::Refused,
        ] {
            assert!(!terminal_auth_failure(&remote, &other.into()));
        }
        let error = remote.attest_server().await.unwrap_err();
        assert_eq!(
            relay_error(&error),
            Some(RemoteAdmissionError::Unauthorized)
        );
        let expired = terminal_auth_failure(&remote, &error);
        assert!(terminal_admission_failure(&remote, &error));
        assert!(!remote.client.tls_pin_mismatch());
        assert_eq!(remote.client.server_platform(), None);
        assert!(expired, "relayed /api/meta 401 must require authentication");
    });
}
