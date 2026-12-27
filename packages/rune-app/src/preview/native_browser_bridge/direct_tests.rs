//! A preview of another computer: what a page loaded by this computer may do, and what it
//! loses once the server serves it again.
use super::super::{WebViewEvent, bridge::Site, host_common::EmbeddedHostOwner};
use super::{dispatch::listed, tests::connected_project_state, *};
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

/// Whether a command naming this window reaches it.
fn routed(s: &State, holder: &Holder, target: &str) -> bool {
    let params = json!({"sessionID": holder.1.session, "target": target});
    route(s, &params, holder).is_ok()
}

#[test]
fn a_sign_in_window_of_the_servers_page_never_becomes_the_agents() {
    let wake = crate::init().wake.clone();
    let (mut s, backend, tab) = connected_project_state();
    s.preview
        .native_browser_hold
        .seed_passive_hold_for_test(&tab, backend.clone());
    let holder = (tab.clone(), backend.clone());
    let mut root = PlatformHost::preview_for_test(&tab, &backend.session);
    root.set_site(Some(site()));
    root.on_event(&source(&format!("{CONTENT}/a")));

    let mut login = child_of(&root, &tab, &backend.session);
    login.document_mut().check_link(&wake);
    assert!(login.document().off_site && !login.document().checking_link());
    // Even on a page that passes every other test.
    login.document_mut().confirm_link(PUBLIC);
    let id = login.document().witness();
    s.preview.platform = root;
    s.preview.platform.popups.push(login);

    s.preview.platform.on_event(&source(PUBLIC));
    s.preview.platform.document_mut().confirm_link(PUBLIC);
    let child = child_of(&s.preview.platform, &tab, &backend.session);
    let child_id = child.document().witness();
    assert!(listed(child.document()));
    s.preview.platform.popups.push(child);
    assert!(routed(&s, &holder, &child_id));
    assert!(!routed(&s, &holder, &id));
    assert!(!listed(s.preview.platform.popups[0].document()));

    // Through an unconfirmed address back to the server's page.
    s.preview.platform.on_event(&source("https://other.test/"));
    s.preview
        .platform
        .on_event(&source(&format!("{CONTENT}/b")));
    assert_eq!(s.preview.platform.popups.len(), 1);
    assert!(s.preview.platform.popups[0].document().user_only);
}

#[test]
fn a_blank_window_of_an_unconfirmed_child_is_never_promoted() {
    let wake = crate::init().wake.clone();
    let root = public_page("tab", "session");
    let mut child = child_of(&root, "tab", "session");
    child.on_event(&source("http://127.0.0.1:631/"));

    let mut nested = child.document().child();
    nested.observe(&WebViewEvent::Ready);
    nested.observe(&source("about:blank"));
    nested.check_link(&wake);
    assert!(nested.user_only && nested.off_site && !listed(&nested));
}
