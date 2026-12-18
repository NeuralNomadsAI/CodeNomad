use super::*;

fn profile(id: &str, url: &str) -> RemoteServerProfile {
    RemoteServerProfile {
        id: id.into(),
        name: id.into(),
        base_url: url.into(),
        skip_tls_verify: false,
        tls_pin: None,
        ssh: None,
        extra: Default::default(),
    }
}

#[test]
fn switching_between_tabs_on_same_saved_server_preserves_connection_and_generation() {
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let l = s.screen.launcher_mut().unwrap();
    let backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
    let first = Selection::fixture_connected(
        profile("srv-a", "http://127.0.0.1:9999"),
        backend.clone(),
        "server-1".into(),
    );
    assert!(activate(l, Some(first)));
    let gen_after_first = l.connection_generation;
    l.projects = vec![Project {
        id: "ws-1".into(),
        path: "/srv/one".into(),
        temporary: false,
    }];

    // Switching to a second tab bound to the same saved server must short-circuit without
    // bumping connection_generation or dropping cached projects.
    let second = Selection::fixture_connected(
        profile("srv-a", "http://127.0.0.1:9999"),
        backend.clone(),
        "server-1".into(),
    );
    assert!(
        !activate(l, Some(second)),
        "same-server tab switch must reuse active connection without tearing down SSE"
    );
    assert_eq!(l.connection_generation, gen_after_first);
    assert_eq!(l.projects.len(), 1);

    // When re-authentication is required, same-server activation must still reset auth state.
    l.authentication_required = true;
    let auth_retry = Selection::fixture_connected(
        profile("srv-a", "http://127.0.0.1:9999"),
        backend.clone(),
        "server-1".into(),
    );
    assert!(activate(l, Some(auth_retry)));
    assert!(!l.authentication_required);
    let gen_after_auth_reset = l.connection_generation;
    assert_eq!(gen_after_auth_reset, gen_after_first.wrapping_add(1));

    // Switching to a different saved server must still tear down and bump generation.
    let other = Selection::fixture_connected(
        profile("srv-b", "http://127.0.0.1:9998"),
        Backend::unauthenticated("http://127.0.0.1:9998").unwrap(),
        "server-2".into(),
    );
    assert!(activate(l, Some(other)));
    assert_eq!(
        l.connection_generation,
        gen_after_auth_reset.wrapping_add(1)
    );
}
