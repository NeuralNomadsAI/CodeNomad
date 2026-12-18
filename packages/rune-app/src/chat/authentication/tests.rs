use super::*;

#[test]
fn home_recovery_rejects_malformed_and_wrong_origin_pairing_links() {
    let mut state = crate::init();
    let backend = Backend::unauthenticated("https://home.example.test/").unwrap();
    state.direct_authentication.challenge = Some(Challenge {
        target: Target::HomeServer,
        auth_mode: HomeAuthMode::Pairing,
        managed: false,
        dismissed: false,
        backend: backend.clone(),
        initial_backend: backend,
        expected_server: None,
        pending_pairing: None,
        flight: None,
        required: true,
        error: None,
    });
    for raw in [
        "https://home.example.test/remote-pair#",
        "https://other.example.test/remote-pair#fixture",
    ] {
        state.direct_authentication.password = TextEdit::new(raw);
        submit(&mut state);
        let challenge = state.direct_authentication.challenge.as_ref().unwrap();
        assert_eq!(challenge.error, Some("remoteBrowse.pairingLinkInvalid"));
        assert!(challenge.flight.is_none());
        assert!(state.direct_authentication.password.text.is_empty());
    }
}
