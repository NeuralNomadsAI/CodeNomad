use super::*;

fn held_page() -> (State, Lease) {
    let (mut s, backend, tab) = connected_project_state();
    let mut bridge = isolated_bridge(s.wake.clone());
    parked_held_session(
        &mut s,
        &mut bridge,
        &tab,
        &backend,
        "ses_held",
        "https://example.test/",
    );
    let lease = bridge.pages.into_values().next().unwrap().lease.unwrap();
    (s, lease)
}

#[test]
fn replacing_the_root_on_press_acknowledges_only_the_press_and_retires_the_release() {
    for (kind, delivered) in [
        (InFlightKind::NativePress, true),
        (InFlightKind::Op { is_cleanup: false }, false),
    ] {
        let (mut s, lease) = held_page();
        let doc = s
            .preview
            .parked
            .get_mut(&lease.page)
            .unwrap()
            .document_mut();
        doc.read_token = Some("before".into());
        let reply = poll::finish_inflight(
            &mut s,
            &lease.view,
            &lease.page,
            kind,
            r#"{"document":"after","result":{}}"#,
        );
        assert_eq!(reply.is_ok(), delivered);
        assert!(!lease_valid(&s, &lease, false));
    }
}

#[test]
fn input_the_page_reader_refused_is_not_delivered() {
    // A lease with no token yet, and one whose document the reader no longer has.
    for known in [None, Some("before")] {
        let (mut s, lease) = held_page();
        let doc = s
            .preview
            .parked
            .get_mut(&lease.page)
            .unwrap()
            .document_mut();
        doc.read_token = known.map(str::to_owned);
        let reply = poll::finish_inflight(
            &mut s,
            &lease.view,
            &lease.page,
            InFlightKind::Op { is_cleanup: false },
            r#"{"document":"after","result":{"refused":true}}"#,
        );
        assert!(reply.unwrap_err().contains("changed"));
    }
}

#[test]
fn only_navigation_in_the_same_view_acknowledges_a_press_before_its_reply() {
    for replaced in [false, true] {
        let (mut s, mut lease) = held_page();
        let doc = s
            .preview
            .parked
            .get_mut(&lease.page)
            .unwrap()
            .document_mut();
        doc.observe(&WebViewEvent::NavigationStarting(
            "https://example.test/next".into(),
        ));
        if replaced {
            doc.registration = "other".into();
        }
        let (reply, result) = bounded(1);
        lease.inflight = Some(InFlight {
            kind: InFlightKind::NativePress,
            content: bounded(1).1,
            reply,
            failure: "press failed",
        });
        poll::release_lease(&s, lease);
        assert_eq!(result.try_recv().unwrap().is_ok(), !replaced);
    }
}
