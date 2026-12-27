use super::*;
use crate::preview::native_browser_bridge::frames::prepare;

#[test]
fn an_expired_visual_operation_releases_its_own_viewport_without_claiming_navigation() {
    let (mut s, backend, tab) = connected_project_state();
    let mut bridge = isolated_bridge(s.wake.clone());
    for session in ["first", "second"] {
        parked_held_session(
            &mut s,
            &mut bridge,
            &tab,
            &backend,
            session,
            "https://example.test/",
        );
    }
    let first = PreviewKey::new(&*tab, "first");
    let second = PreviewKey::new(&*tab, "second");
    let host = s.preview.parked.get(&first).unwrap();
    let other = s.preview.parked.get(&second).unwrap();
    let mut lease = bridge.pages.get_mut(&first).unwrap().lease.take().unwrap();
    prepare(host, &mut lease, &PageOp::Tree).unwrap();
    assert!(!host.document().geometry_held());
    prepare(host, &mut lease, &PageOp::Screenshot).unwrap();
    assert!(host.document().geometry_held());
    assert!(!other.document().geometry_held());
    assert!(!host.document().visible);

    let (reply, result) = bounded(1);
    lease.inflight = Some(InFlight {
        kind: InFlightKind::Screenshot,
        content: bounded(1).1,
        reply,
        failure: "capture failed",
    });
    lease.expires = Instant::now();
    poll::release_lease(&s, lease);
    let error = result.try_recv().unwrap().unwrap_err();
    assert!(error.contains("expired") && !error.contains("changed"));
    assert!(!host.document().geometry_held());
}
