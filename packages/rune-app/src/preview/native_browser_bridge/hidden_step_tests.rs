//! A hidden preview takes input and captures, and never keeps a step queued past its deadline.
use super::{
    poll::STEP_EXPIRED,
    tests::{connected_project_state, isolated_bridge, parked_held_session},
    *,
};

#[test]
fn a_hidden_page_holds_its_geometry_for_a_visual_step_until_that_step_expires() {
    let (mut s, backend, tab) = connected_project_state();
    let mut bridge = isolated_bridge(s.wake.clone());
    let (lease, _) = parked_held_session(
        &mut s,
        &mut bridge,
        &tab,
        &backend,
        &backend.session,
        "https://example.test/",
    );
    let page = PreviewKey::new(&*tab, &*backend.session);
    assert_eq!(
        Document::new().page_op_refusal(&PageOp::Screenshot),
        None,
        "a hidden document takes the step"
    );
    let (reply, failed) = bounded(1);
    bridge
        .delivery
        .0
        .try_send(Message::Step(PageStep::Op {
            lease,
            op: PageOp::Screenshot,
            upload: None,
            reply,
        }))
        .unwrap();
    s.preview.native_browser_bridge = Some(bridge);
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    let held = |s: &State| {
        s.preview
            .parked
            .get(&page)
            .unwrap()
            .document()
            .geometry_held()
    };
    rt.update(|s, tx| {
        poll(s, tx);
    });
    // This test host has no native view, so the step itself fails.
    let message = failed.try_recv().unwrap().unwrap_err();
    assert!(message.starts_with("The hidden preview"), "{message}");
    assert_eq!(held(&rt.state), cfg!(target_os = "windows"));

    let (_unanswered, content) = bounded(1);
    let (reply, expired) = bounded(1);
    let bridge = rt.state.preview.native_browser_bridge.as_mut().unwrap();
    let work = bridge.pages.get_mut(&page).unwrap();
    work.lease.as_mut().unwrap().inflight = Some(InFlight {
        kind: InFlightKind::Screenshot,
        content,
        reply,
        failure: "Browser preview operation failed",
        deadline: Some(Instant::now()),
    });
    rt.update(|s, tx| {
        poll(s, tx);
    });
    assert_eq!(expired.try_recv().unwrap(), Err(STEP_EXPIRED.into()));
    let bridge = rt.state.preview.native_browser_bridge.as_ref().unwrap();
    assert!(bridge.pages.is_empty());
    assert!(!held(&rt.state));
}
