//! Steps a preview that draws no frame must refuse or give up on, never leave queued.
use codenomad_desktop_webview::{KeyboardEvent, PointerEvent, WheelEvent};

use super::{
    document::HIDDEN_REFUSAL,
    poll::STEP_EXPIRED,
    tests::{connected_project_state, isolated_bridge, parked_held_session},
    *,
};

#[test]
fn a_hidden_preview_refuses_only_input_and_captures() {
    let refused = [
        PageOp::Pointer(PointerEvent {
            kind: "mouseMoved",
            x: 1.0,
            y: 1.0,
            button: None,
            buttons: None,
            click_count: None,
            modifiers: 0,
        }),
        PageOp::Wheel(WheelEvent {
            x: 1.0,
            y: 1.0,
            delta_x: 0.0,
            delta_y: 450.0,
            modifiers: 0,
        }),
        PageOp::Keyboard(KeyboardEvent {
            kind: "keyDown",
            key: "a".into(),
            code: "KeyA".into(),
            windows_virtual_key_code: 65,
            modifiers: 0,
            text: None,
            location: None,
        }),
        PageOp::InsertText { text: "a".into() },
        PageOp::Screenshot,
    ];
    let mut doc = Document::new();
    let expected = cfg!(target_os = "windows").then_some(HIDDEN_REFUSAL);
    for op in &refused {
        assert_eq!(doc.page_op_refusal(op), expected);
    }
    for op in [
        PageOp::Viewport,
        PageOp::Evaluate {
            script: "1".into(),
            handle: None,
            deadline: Instant::now(),
        },
    ] {
        assert_eq!(doc.page_op_refusal(&op), None);
    }
    doc.visible = true;
    for op in &refused {
        assert_eq!(doc.page_op_refusal(op), None);
    }
}

#[test]
fn an_unanswered_step_expires_before_its_lease_and_frees_the_page() {
    let (mut s, backend, tab) = connected_project_state();
    let mut bridge = isolated_bridge(s.wake.clone());
    parked_held_session(
        &mut s,
        &mut bridge,
        &tab,
        &backend,
        &backend.session,
        "https://example.test/",
    );
    let (_unanswered, content) = bounded(1);
    let (reply, result) = bounded(1);
    let work = bridge.pages.values_mut().next().unwrap();
    work.lease.as_mut().unwrap().inflight = Some(InFlight {
        kind: InFlightKind::Op { is_cleanup: false },
        content,
        reply,
        failure: "Browser preview operation failed",
        deadline: Some(Instant::now()),
    });
    s.preview.native_browser_bridge = Some(bridge);
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    rt.update(|s, tx| {
        poll(s, tx);
    });
    assert_eq!(result.try_recv().unwrap(), Err(STEP_EXPIRED.into()));
    let bridge = rt.state.preview.native_browser_bridge.as_ref().unwrap();
    assert!(bridge.pages.is_empty());
}
