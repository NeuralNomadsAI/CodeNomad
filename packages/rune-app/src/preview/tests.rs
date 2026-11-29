use super::*;
use crate::strings::with_locale;
use codenomad_client::sidecars::{PrefixMode, SideCarStatus};
use rune::{Env, Runtime};
use rune_theme_codenomad::layout;

fn test_state() -> State {
    let mut s = crate::init();
    s.screen = crate::Screen::Chat { launcher: None };
    s
}

#[test]
fn single_owner_conflict_and_revision_transfer_render_and_switch() {
    let mut s = test_state();
    // Tab A claims session "ses-1"
    let (owner_a, _) = s
        .preview
        .owners
        .request("ses-1", MAIN_WINDOW_ID, "tab-a", None);
    assert_eq!(owner_a.instance_id, "tab-a");
    s.preview.sessions.insert(
        "ses-1".into(),
        SessionPreview::new("http://localhost:3000/".into(), false),
    );

    // Direct tab ("direct") tries to show same session "ses-1" -> conflict!
    s.preview
        .shown
        .insert(("direct".into(), "direct-session".into()));
    let (owner_other, _) =
        s.preview
            .owners
            .request("direct-session", MAIN_WINDOW_ID, "other-tab", None);
    s.preview.sessions.insert(
        "direct-session".into(),
        SessionPreview::new("http://localhost:3000/".into(), false),
    );

    let mut rt = Runtime::new(
        s,
        |s, cx| layout::render(cx, |_| with_locale("en", || view::view(s))),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("Preview open in another tab"),
        "conflict status must render: {tree}"
    );
    assert!(rt.find("web-preview-owner-go").is_some());
    assert!(rt.find("web-preview-owner-transfer").is_some());

    // Clicking "Open here" transfers ownership to "direct" with exact revision.
    let transfer = rt.find("web-preview-owner-transfer").unwrap();
    rt.pointer_down(transfer.0, transfer.1);
    rt.pointer_up(transfer.0, transfer.1);
    rt.frame(0.02);

    let new_owner = rt.state.preview.owners.get("direct-session").unwrap();
    assert_eq!(new_owner.instance_id, "direct");
    assert!(new_owner.revision > owner_other.revision);
    assert!(rt.find("web-preview-owner-transfer").is_none());
    assert!(rt.find("web-preview-address").is_some());
}

#[test]
fn native_preview_hides_immediately_when_modal_or_overlay_opens() {
    let mut s = test_state();
    s.preview
        .owners
        .request("direct-session", MAIN_WINDOW_ID, "direct", None);
    s.preview
        .shown
        .insert(("direct".into(), "direct-session".into()));
    s.preview.sessions.insert(
        "direct-session".into(),
        SessionPreview::new("http://localhost:3000/".into(), false),
    );
    s.preview.viewport_bounds = Some([20.0, 60.0, 800.0, 500.0]);

    sync(&mut s);
    assert!(
        s.preview.last_visible_for_test,
        "unoccluded active preview with valid bounds must be visible"
    );

    // Opening mobile header overflow menu must immediately hide the child webview.
    s.shell.header_menu_open = true;
    assert!(is_occluded(&s));
    sync(&mut s);
    assert!(
        !s.preview.last_visible_for_test,
        "occluded preview under header menu must hide native child view"
    );

    // Closing the menu restores visibility.
    s.shell.header_menu_open = false;
    assert!(!is_occluded(&s));
    sync(&mut s);
    assert!(s.preview.last_visible_for_test);
}

#[test]
fn sidecar_preview_renders_locked_base_and_clamps_traversal_paths() {
    let sidecar = SideCar {
        id: "docs".into(),
        name: "Docs".into(),
        port: 4000,
        insecure: true,
        prefix_mode: PrefixMode::Preserve,
        status: SideCarStatus::Running,
        created_at: "t".into(),
        updated_at: "t".into(),
    };
    let backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    let preview = SideCarPreview::new(sidecar, backend);
    assert_eq!(preview.locked_base_label(), "Docs:4000/sidecars/docs");
    assert_eq!(
        preview.resolve_relative_path("guide/intro"),
        "http://127.0.0.1:9898/sidecars/docs/guide/intro"
    );
    // Path traversal, encoded dots, and backslashes stay clamped under `/sidecars/docs/`.
    assert_eq!(
        preview.resolve_relative_path("../../api/sidecars?a=1#frag"),
        "http://127.0.0.1:9898/sidecars/docs/api/sidecars?a=1#frag"
    );
    assert_eq!(
        preview.resolve_relative_path("%2e%2e/%2e%2e/secret"),
        "http://127.0.0.1:9898/sidecars/docs/secret"
    );
    assert_eq!(
        preview.resolve_relative_path(r"\..\nested\page"),
        "http://127.0.0.1:9898/sidecars/docs/nested/page"
    );
    assert_eq!(
        preview.display_path_from_url("http://127.0.0.1:9898/sidecars/docs/guide/intro"),
        "/guide/intro"
    );
    // Sibling SideCar ID prefix collision (`docs` vs `docs2`) never leaks tail.
    assert_eq!(
        preview.display_path_from_url("http://127.0.0.1:9898/sidecars/docs2/guide"),
        "/"
    );

    let mut s = test_state();
    s.preview.active_sidecar = Some(preview);
    let mut rt = Runtime::new(
        s,
        |s, cx| layout::render(cx, |_| with_locale("en", || view::view(s))),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Docs:4000/sidecars/docs"), "{tree}");
    assert!(rt.find("web-preview-close").is_some());
}

#[test]
fn restricted_preview_never_navigates_without_proxy_token_and_close_releases_owner() {
    let mut s = test_state();
    let mut restricted = SessionPreview::new("http://localhost:3000/".into(), true);
    assert!(!restricted.can_navigate_resolved());
    assert!(restricted.resolved_url.is_empty());
    restricted.error = Some("Connection failed".into());
    s.preview
        .sessions
        .insert("direct-session".into(), restricted);
    s.preview
        .owners
        .request("direct-session", MAIN_WINDOW_ID, "direct", None);
    s.preview
        .shown
        .insert(("direct".into(), "direct-session".into()));
    s.preview.viewport_bounds = Some([0.0, 0.0, 800.0, 600.0]);

    // Restricted entry without proxy_token stays hidden even when unoccluded with bounds.
    sync(&mut s);
    assert!(!s.preview.last_visible_for_test);

    // Closing the active preview releases session ownership so another tab can open cleanly.
    let mut rt = Runtime::new(
        s,
        |s, cx| layout::render(cx, |_| with_locale("en", || view::view(s))),
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.update(|s, tx| close_active(s, tx));
    assert!(rt.state.preview.owners.get("direct-session").is_none());
}
