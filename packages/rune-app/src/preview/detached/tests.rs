use super::{Transfer, detach_active, redock};

#[test]
fn rollback_before_layout_restores_the_original_docked_rectangle() {
    let mut s = crate::init();
    s.screen = crate::Screen::Chat { launcher: None };
    s.preview.sessions.insert(
        super::super::PreviewKey::new("direct", "direct-session"),
        super::super::SessionPreview::new(super::super::DEFAULT_PREVIEW_URL.into(), false),
    );
    let bounds = [20.0, 60.0, 800.0, 500.0];
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (960.0, 640.0),
        rune::Env::new(true, 1.0),
    );
    rt.update(super::super::toggle_active_session);
    rt.state.preview.viewport_bounds = Some(bounds);
    rt.update(detach_active);
    let detached = rt.state.preview.detached.as_mut().unwrap();
    // Headless Rune creates no OS controller; simulate its wait for the new window.
    detached.pending = Some(Transfer::Detach);
    rt.update(redock);
    assert_eq!(rt.state.preview.viewport_bounds, Some(bounds));
    assert!(super::super::is_showing_for_active_session(&rt.state));
}
