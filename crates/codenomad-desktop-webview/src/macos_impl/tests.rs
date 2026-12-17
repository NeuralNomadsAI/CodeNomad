use super::support::{ObservedLocation, appkit_frame_for_bounds, nsuuid_from_identifier};
use crate::{Bounds, WebViewEvent};

#[test]
fn same_url_history_changes_are_reported_once() {
    let mut observed = ObservedLocation::default();
    let url = "https://example.test/";
    let mut events = vec![
        WebViewEvent::SourceChanged(url.into()),
        WebViewEvent::NavigationCompleted {
            success: true,
            can_go_back: false,
            can_go_forward: false,
        },
    ];
    observed.sync(&mut events, url.into(), (false, false));
    assert_eq!(events.len(), 2);
    for (can_go_back, can_go_forward) in [(true, false), (false, true)] {
        events.clear();
        observed.sync(&mut events, url.into(), (can_go_back, can_go_forward));
        assert_eq!(
            events,
            [WebViewEvent::HistoryChanged {
                can_go_back,
                can_go_forward
            }]
        );
        events.clear();
        observed.sync(&mut events, url.into(), (can_go_back, can_go_forward));
        assert!(events.is_empty());
    }
}

#[test]
fn appkit_frame_flips_y_for_non_flipped_superview_and_scales_hidpi() {
    let bounds = Bounds {
        x: 20,
        y: 100,
        width: 800,
        height: 600,
    };
    let non_flipped = appkit_frame_for_bounds(bounds, 2.0, 500.0, false);
    assert_eq!(non_flipped.origin.x, 10.0);
    // Logical y=50, h=300 inside parent height=500 -> bottom-left y = 500 - 50 - 300 = 150
    assert_eq!(non_flipped.origin.y, 150.0);
    assert_eq!(non_flipped.size.width, 400.0);
    assert_eq!(non_flipped.size.height, 300.0);

    let flipped = appkit_frame_for_bounds(bounds, 2.0, 500.0, true);
    assert_eq!(flipped.origin.x, 10.0);
    assert_eq!(flipped.origin.y, 50.0);
}

#[test]
fn nsuuid_from_identifier_preserves_exact_16_bytes() {
    let id = [
        0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32,
        0x10,
    ];
    let uuid = nsuuid_from_identifier(id).expect("valid NSUUID");
    assert_eq!(
        uuid.UUIDString().to_string().to_ascii_lowercase(),
        "01234567-89ab-cdef-fedc-ba9876543210"
    );
}
