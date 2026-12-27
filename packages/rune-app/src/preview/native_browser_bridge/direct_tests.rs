//! A preview of another computer: what a page loaded by this computer may do, and what it
//! loses once the server serves it again.
use super::super::{SessionPreview, WebViewEvent, bridge::Site, host_common::EmbeddedHostOwner};
use super::{
    dispatch::{CHILD_ADDRESS, dispatch},
    tests::{connected_project_state_on, isolated_bridge},
    *,
};
use codenomad_client::settings::servers::{RemoteServerProfile, admit_profile};
use serde_json::json;

const CONTENT: &str = "http://cap.preview.localhost:4999/previews/tok";
const PUBLIC: &str = "https://public.test/app";

fn source(url: &str) -> WebViewEvent {
    WebViewEvent::SourceChanged(url.into())
}

fn site() -> Site {
    Site::new(CONTENT, "http://localhost:3000/", "tok").unwrap()
}

/// As `preview::poll` leaves the view of a public address.
fn public_site() -> Site {
    let mut site = site();
    site.set_direct(PUBLIC);
    site
}

fn public_page(tab: &str, session: &str) -> PlatformHost {
    let mut host = PlatformHost::preview_for_test(tab, session);
    host.set_site(Some(public_site()));
    host.on_event(&WebViewEvent::Ready);
    host.on_event(&source(PUBLIC));
    host
}

fn child_of(host: &PlatformHost, tab: &str, session: &str) -> PlatformHost {
    let mut child = PlatformHost::preview_for_test(tab, session);
    *child.document_mut() = host.document().child();
    child.on_event(&WebViewEvent::Ready);
    child.on_event(&source(PUBLIC));
    child
}

fn refuses_evaluation(host: &PlatformHost) -> bool {
    host.document()
        .page_op_refusal(&PageOp::Evaluate {
            script: "1".into(),
            handle: None,
            deadline: Instant::now(),
        })
        .is_some()
}

#[test]
fn a_public_page_is_unrestricted_until_the_server_serves_it_again() {
    let mut host = PlatformHost::preview_for_test("tab", "session");
    host.set_site(Some(site()));
    host.on_event(&source(&format!("{CONTENT}/a")));
    assert!(host.document().is_proxied() && refuses_evaluation(&host));

    // A link to a public site stays unreadable until that origin is confirmed.
    host.on_event(&source(PUBLIC));
    assert!(host.document().off_site && host.document().is_proxied());
    host.document_mut().confirm_link(PUBLIC);
    assert!(!host.document().is_proxied() && !refuses_evaluation(&host));

    let child = child_of(&host, "tab", "session");
    host.popups.push(child);
    let other = "https://other.test/";
    host.on_event(&source(other));
    assert!(host.document().off_site);
    host.document_mut().confirm_link(other);
    assert!(!host.document().off_site && !host.document().is_proxied());
    assert_eq!(host.popups.len(), 1);

    // Back, or a redirect, to the server's page.
    host.on_event(&source(&format!("{CONTENT}/a")));
    assert_eq!(host.document().url, "http://localhost:3000/a");
    assert!(host.document().is_proxied() && refuses_evaluation(&host));
    assert!(host.popups.is_empty());

    // Its own sign-in window survives its navigations.
    host.popups.push(PlatformHost::default());
    host.on_event(&source(&format!("{CONTENT}/b")));
    assert_eq!(host.popups.len(), 1);
}

#[test]
fn a_child_window_keeps_the_guard_and_confirms_its_own_links() {
    let wake = crate::init().wake.clone();
    let mut doc = public_page("tab", "session").document().child();
    assert!(!doc.is_proxied() && doc.site.is_some());
    let answer = |doc: &mut Document, url: &str| {
        doc.observe(&source(url));
        let (sender, result) = bounded(1);
        doc.link = Some((url.into(), Some(result)));
        sender
    };

    let private = answer(&mut doc, "http://127.0.0.1:631/");
    doc.check_link(&wake);
    assert!(doc.off_site && doc.checking_link());
    private.try_send(false).unwrap();
    doc.check_link(&wake);
    assert!(doc.off_site && doc.is_proxied() && !doc.checking_link());

    let public = answer(&mut doc, "https://login.test/");
    public.try_send(true).unwrap();
    doc.check_link(&wake);
    assert!(!doc.off_site && !doc.is_proxied());

    doc.observe(&source("about:blank"));
    doc.check_link(&wake);
    assert!(!doc.off_site && !doc.is_proxied());

    // The server's content address is never shown, nor driven as this computer's page.
    doc.observe(&source(&format!("{CONTENT}/a")));
    assert_eq!(doc.url, "http://localhost:3000/a");
    assert_eq!(doc.text(CONTENT), "http://localhost:3000");
    assert!(doc.is_proxied());
}

/// The relay binding of a saved server, over a fixture host.
fn relayed_backend() -> (Backend, crate::files::test_http::Http) {
    let host = crate::files::test_http::Http::attested("server", &[]);
    let relay = crate::platform::block_on(async {
        let home = host.backend.clone();
        let profile = RemoteServerProfile {
            id: "studio".into(),
            name: "Studio".into(),
            base_url: home.base.clone(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        let admit = tokio::spawn(async move { admit_profile(&home, &profile).await });
        let body = br#"{"serverId":"server","apiContract":1}"#;
        let header = format!(
            "HTTP/1.1 200 OK\r\nX-CodeNomad-Backend-Authority: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            "a".repeat(43),
            body.len()
        );
        host.accept().await.send(&header, body).await;
        crate::files::test_http::wait(admit).await.unwrap().unwrap()
    });
    (relay, host)
}

#[test]
fn child_windows_of_another_computers_public_page_open_public_sites_only() {
    let (relay, _host) = relayed_backend();
    let (mut s, backend, tab) = connected_project_state_on(relay);
    s.preview
        .native_browser_hold
        .seed_passive_hold_for_test(&tab, backend.clone());
    let mut entry = SessionPreview::new(PUBLIC.into(), true);
    entry.proxy_backend = Some(backend.clone());
    entry.proxy_site = Some(public_site());
    s.preview
        .sessions
        .insert(PreviewKey::new(&*tab, &*backend.session), entry);
    s.preview.platform = public_page(&tab, &backend.session);
    let child = child_of(&s.preview.platform, &tab, &backend.session);
    let child_target = child.document().witness();
    s.preview.platform.popups.push(child);
    let target = s.preview.platform.document().witness();
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );

    rt.update(|s, tx| {
        let mut bridge = isolated_bridge(s.wake.clone());
        let mut refusal = |s: &mut State, target: &str, action: &str, public: bool| {
            let (reply, result) = bounded(1);
            let request = Request {
                method: "browser.execute".into(),
                params: json!({"sessionID":backend.session, "target":target, "public":public,
                    "command":{"action":action, "url":"http://127.0.0.1:3000/"}}),
                holder: (tab.clone(), backend.clone()),
                expires: Instant::now() + Duration::from_secs(30),
                cancelled: Arc::new(|| false),
                reply,
            };
            dispatch(s, tx, &mut bridge, request);
            result.try_recv().unwrap().unwrap_err()
        };
        assert_eq!(refusal(s, &target, "popup", false), CHILD_ADDRESS);
        assert_eq!(refusal(s, &child_target, "navigate", false), CHILD_ADDRESS);
        // Past the guard, a test has no native window to open.
        assert_eq!(
            refusal(s, &target, "popup", true),
            "Cannot open a child browser window"
        );

        s.preview.platform.on_event(&source(CONTENT));
        assert_eq!(
            refusal(s, &child_target, "navigate", true),
            "Browser preview target changed"
        );
        let target = s.preview.platform.document().witness();
        assert_eq!(
            refusal(s, &target, "popup", true),
            "Browser preview target changed or is busy"
        );
    });
}
