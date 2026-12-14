use rune_kit::image_zoom::StageZoom;

#[test]
fn bottom_right_corner_clears_zoom_controls_at_full_pan() {
    type Scene = (rune::Image, StageZoom, bool);
    let cache = rune::ImageCache::new(std::sync::Arc::new(|| {}));
    let image = cache.rgba(2048, 1536, vec![255; 2048 * 1536 * 4]);
    image.wait().expect("decoded image");
    let mut rt = rune::Runtime::new(
        (image, StageZoom::new(), true),
        |(image, zoom, visible), _| {
            if *visible {
                super::image::<Scene>(image, "large.png", "en", zoom, |s| &mut s.1)
            } else {
                rune::el()
            }
        },
        (848.0, 648.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(1.0);
    for scale in [1.0, 1.25, 2.0, 8.0] {
        rt.update(|(_, zoom, _), tx| zoom.zoom_at(scale, [424.0, 324.0], tx));
        rt.frame(1.0);
        rt.update(|(_, zoom, _), tx| zoom.pan_by([-10_000.0; 2], tx));
        rt.frame(1.0);
        let elements = rt.elements();
        let rect = |label| {
            elements
                .iter()
                .find(|el| el.label.as_deref() == Some(label))
                .unwrap_or_else(|| panic!("missing {label}"))
                .rect
        };
        let [x, y, w, h] = rect("large.png");
        let bar = rect(crate::attachment::zoom_labels("en")[3]);
        assert_eq!(rt.state.1.scale(), scale);
        assert!(x + w > 424.0 && x + w <= 848.0 && y + h > 324.0 && y + h <= 648.0);
        assert!(
            x + w <= bar[0] || y + h <= bar[1],
            "at {scale}× the corner {:?} is behind {bar:?}",
            [x + w, y + h]
        );
    }
    let corner = rt.state.1.rect();
    rt.update(|s, _| s.2 = false);
    rt.frame(1.0);
    rt.update(|s, _| s.2 = true);
    rt.frame(1.0);
    assert_eq!(rt.state.1.rect(), corner, "returning to the same image");
}
