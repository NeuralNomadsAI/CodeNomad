//! Chromium draws no frame for a hidden view, so input and captures sent to it never return.
use super::{Bounds, CachedGeometry, GeometryTarget, PlatformHost};

impl PlatformHost {
    /// Draws a hidden view outside its window, at its size and without moving focus. The
    /// caller holds the document's geometry, which keeps `sync_geometry` off the view.
    pub(in crate::preview) fn draw_offscreen(&mut self) {
        if let Some(mut view) = self.embedded.view.take() {
            self.draw_offscreen_on(&mut view);
            self.embedded.view = Some(view);
        }
    }

    fn draw_offscreen_on(&mut self, target: &mut impl GeometryTarget) {
        let Some((bounds, scale)) = self.bounds else {
            return;
        };
        let outside = Bounds {
            x: -32_000,
            y: -32_000,
            ..bounds
        };
        if target.set_bounds(outside, scale).is_ok() {
            target.set_visible(true);
            self.last_geometry = Some(CachedGeometry::Offscreen);
        }
    }

    /// Hides a view drawn off screen once nothing holds its geometry.
    pub(in crate::preview) fn settle_offscreen(&mut self) {
        if let Some(mut view) = self.embedded.view.take() {
            self.settle_offscreen_on(&mut view);
            self.embedded.view = Some(view);
        }
    }

    fn settle_offscreen_on(&mut self, target: &mut impl GeometryTarget) {
        if self.last_geometry != Some(CachedGeometry::Offscreen) || self.document.geometry_held() {
            return;
        }
        target.set_visible(false);
        if let Some((bounds, scale)) = self.bounds {
            let _ = target.set_bounds(bounds, scale);
        }
        self.last_geometry = Some(CachedGeometry::Hidden);
    }
}

#[cfg(test)]
#[test]
fn a_hidden_view_stays_drawn_off_screen_only_while_its_geometry_is_held() {
    use super::{Preset, WebViewError};

    #[derive(Default)]
    struct Target {
        bounds: Option<Bounds>,
        visible: bool,
    }
    impl GeometryTarget for Target {
        fn set_bounds(&mut self, bounds: Bounds, _: f64) -> Result<(), WebViewError> {
            self.bounds = Some(bounds);
            Ok(())
        }
        fn set_preview_profile(&mut self, _: Option<[u32; 2]>, _: f64) -> bool {
            true
        }
        fn set_visible(&mut self, visible: bool) {
            self.visible = visible;
        }
    }

    let mut host = PlatformHost::default();
    let mut target = Target::default();
    let rect = Some([10.0, 20.0, 800.0, 600.0]);
    let sync = |host: &mut PlatformHost, target: &mut Target, visible| {
        host.sync_geometry_on(target, rect, 1.0, visible, Preset::Responsive)
    };
    sync(&mut host, &mut target, true);
    let shown = target.bounds.unwrap();
    sync(&mut host, &mut target, false);

    let held = host.document.geometry.clone();
    host.draw_offscreen_on(&mut target);
    let outside = target.bounds.unwrap();
    assert!(target.visible && outside.x + (outside.width as i32) < 0);
    assert_eq!((outside.width, outside.height), (shown.width, shown.height));
    // Neither hidden syncs nor the user's return disturb the running operation.
    for visible in [false, true] {
        sync(&mut host, &mut target, visible);
        host.settle_offscreen_on(&mut target);
        assert!(target.visible && target.bounds == Some(outside));
    }

    drop(held);
    host.settle_offscreen_on(&mut target);
    assert!(!target.visible && target.bounds == Some(shown));
    sync(&mut host, &mut target, true);
    assert!(target.visible && host.document.visible);
}
