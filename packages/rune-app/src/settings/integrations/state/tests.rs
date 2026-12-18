use super::{IntegrationsSnapshot, LoadState, Panel, mutations::AttachProbe, reads::ReadFlight};
use codenomad_client::{bounded, settings::integrations as api};

#[test]
fn poll_read_clears_flight_and_marks_error_when_channel_closes() {
    let (cancel, _cancelled) = bounded(1);
    let (out, rx) = bounded(1);
    let mut panel = Panel {
        load: LoadState::Loading,
        read_flight: Some(ReadFlight {
            cancel,
            rx,
            epoch: 0,
            session_epoch: 0,
        }),
        ..Panel::default()
    };
    assert!(!panel.poll_read(1.0));
    assert!(panel.reading());
    assert!(matches!(panel.load, LoadState::Loading));

    drop(out);
    assert!(panel.poll_read(2.0));
    assert!(!panel.reading());
    assert!(matches!(panel.load, LoadState::Error));
}

#[test]
fn poll_attach_probe_clears_flight_and_sets_retry_notice_when_channel_closes() {
    crate::strings::with_locale("en", || {
        let (cancel, _cancelled) = bounded(1);
        let (out, rx) = bounded(1);
        let mut panel = Panel {
            scope: Some((
                "http://127.0.0.1:9".into(),
                "ws_1".into(),
                Some("ses_1".into()),
            )),
            online: true,
            directory: Some("/repo".into()),
            session: Some("ses_1".into()),
            load: LoadState::Ready(IntegrationsSnapshot {
                directory: "/repo".into(),
                catalog_state: api::CatalogState::Fresh,
                fetched_at: None,
                integrations: vec![],
                ambiguous_sources: vec![],
            }),
            attach_probe: Some(AttachProbe {
                id: "blender".into(),
                app_name: "Blender".into(),
                expected_offer: None,
                authority: 0,
                epoch: 0,
                session_epoch: 0,
                directory: "/repo".into(),
                session_id: "ses_1".into(),
                cancel,
                rx,
            }),
            ..Panel::default()
        };
        assert!(!panel.poll_attach_probe());
        assert!(panel.busy());
        assert!(panel.notice.is_none());

        drop(out);
        assert!(panel.poll_attach_probe());
        assert!(!panel.busy());
        assert!(panel.notice.as_ref().is_some_and(|n| n.error));
    });
}
