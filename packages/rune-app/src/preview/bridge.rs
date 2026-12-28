//! Decode only the messages emitted by the current sandboxed preview document.
#[cfg(any(test, target_arch = "wasm32"))]
pub(super) mod steps;

#[cfg(any(test, target_arch = "wasm32"))]
pub(super) use codenomad_client::previews::FrameHistoryAction as HistoryAction;
#[cfg(any(test, not(any(target_os = "android", target_os = "ios"))))]
use serde_json::Value;
use url::{Position, Url};

#[cfg(any(test, target_arch = "wasm32"))]
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Message {
    Location(String, String, HistoryAction),
    Select(Element),
}

#[cfg(any(test, target_arch = "wasm32"))]
#[derive(Default)]
pub(super) struct Document(Option<String>);

#[cfg(any(test, target_arch = "wasm32"))]
impl Document {
    pub(super) fn current(&self) -> Option<&str> {
        self.0.as_deref()
    }

    pub(super) fn admit(&mut self, id: &str, message: &Message) -> bool {
        if self.current() == Some(id) {
            return true;
        }
        if matches!(message, Message::Location(_, _, HistoryAction::Load))
            || (self.0.is_none() && matches!(message, Message::Location(..)))
        {
            self.0 = Some(id.to_owned());
            return true;
        }
        false
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(super) struct FrameScope {
    pub(super) base: String,
    pub(super) dedicated_origin: Option<String>,
}

#[cfg(any(test, target_arch = "wasm32"))]
impl FrameScope {
    pub(super) fn new(url: &Url, owner_origin: &str) -> Option<Self> {
        let token = url.path().strip_prefix("/previews/")?.split_once('/')?.0;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || token.is_empty()
            || !token
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        {
            return None;
        }
        let origin = &url[..Position::BeforePath];
        let dedicated_origin = if origin == owner_origin {
            None
        } else {
            // The listener's capability names the host; the remote token names the path.
            let capability = url.host_str()?.strip_suffix(".preview.localhost")?;
            if url.scheme() != "http"
                || capability.is_empty()
                || !capability
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            {
                return None;
            }
            Some(origin.to_owned())
        };
        Some(Self {
            base: format!("/previews/{token}"),
            dedicated_origin,
        })
    }

    pub(super) fn accepts_sender(&self, same_window: bool, origin: &str) -> bool {
        same_window && origin == self.dedicated_origin.as_deref().unwrap_or("null")
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(super) fn frame_csp(
    url: &Url,
    base: &str,
    owner_origin: &str,
) -> Option<(String, Option<&'static str>)> {
    let origin = &url[..Position::BeforePath];
    if matches!(url.host(), Some(url::Host::Ipv6(_))) {
        // CSP cannot name an IPv6 literal. Intersect the actual origin with the
        // port and path source in a second policy; multiple sources would be a union.
        let port = url.port_or_known_default()?;
        return (origin == owner_origin).then(|| {
            (
                format!("frame-src {}://*:{port}{base}/", url.scheme()),
                Some("frame-src 'self'"),
            )
        });
    }
    Some((format!("frame-src {origin}{base}/"), None))
}

#[cfg(any(test, not(any(target_os = "android", target_os = "ios"))))]
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Element {
    pub(super) path: String,
    pub(super) tag: String,
    pub(super) label: Option<String>,
    pub(super) role: Option<String>,
    pub(super) selector: Option<String>,
}

#[cfg(any(test, not(any(target_os = "android", target_os = "ios"))))]
fn field<'a>(data: &'a Value, key: &str, limit: usize) -> Option<&'a str> {
    data.get(key)?.as_str().filter(|s| s.len() <= limit)
}

#[cfg(any(test, not(any(target_os = "android", target_os = "ios"))))]
pub(super) fn element(value: &Value) -> Option<Element> {
    let path = field(value, "pagePath", 2048)?;
    let tag = field(value, "tagName", 128)?;
    if tag.is_empty() || !tag.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
        return None;
    }
    let optional = |key, limit| field(value, key, limit).map(str::to_owned);
    Some(Element {
        path: path.to_owned(),
        tag: tag.to_owned(),
        label: optional("ariaLabel", 512).or_else(|| optional("text", 512)),
        role: optional("role", 128),
        selector: optional("selector", 1024),
    })
}

pub(super) fn path_url(base: &str, path: &str) -> Option<Url> {
    if !path.starts_with('/')
        || path.starts_with("//")
        || path.contains('\\')
        || path.chars().any(char::is_control)
    {
        return None;
    }
    let base = Url::parse(base).ok()?;
    let target = base.join(path).ok()?;
    (target[..Position::BeforePath] == base[..Position::BeforePath]).then_some(target)
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(super) fn proxy_location(resolved: &str, path: &str) -> Option<String> {
    let logical = path_url(resolved, path)?;
    let base = Url::parse(resolved).ok()?;
    let token = base.path().strip_prefix("/previews/")?.split('/').next()?;
    let path = &logical[Position::BeforePath..];
    Some(format!(
        "{}/previews/{token}{path}",
        &base[..Position::BeforePath]
    ))
}

/// Keep the grant's two origins together even while the user visits another site.
#[cfg(any(test, not(target_arch = "wasm32")))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Site {
    content: String,
    origin: String,
    direct: Option<url::Origin>,
}

#[cfg(any(test, not(target_arch = "wasm32")))]
impl Site {
    pub(super) fn new(resolved: &str, target: &str, token: &str) -> Option<Self> {
        let resolved = Url::parse(resolved).ok()?;
        let target = Url::parse(target).ok()?;
        Some(Self {
            content: format!("{}/previews/{token}", &resolved[..Position::BeforePath]),
            origin: target[..Position::BeforePath].to_owned(),
            direct: None,
        })
    }

    /// The relay grant stays the same when the view confirms a public link.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn grant(&self) -> &str {
        &self.content
    }

    /// The origin the relayed content stands for.
    #[cfg(any(
        target_os = "android",
        target_os = "ios",
        target_os = "macos",
        target_os = "linux"
    ))]
    pub(super) fn logical_origin(&self) -> &str {
        &self.origin
    }

    /// The site's own path of a page the server's relay serves.
    pub(super) fn served<'a>(&self, observed: &'a str) -> Option<&'a str> {
        observed
            .strip_prefix(&self.content)
            .filter(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
    }

    /// The project's own content, or a public site the browser opened directly.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn serves(&self, observed: &str) -> bool {
        self.served(observed).is_some()
            || self
                .direct
                .as_ref()
                .is_some_and(|origin| Url::parse(observed).is_ok_and(|url| url.origin() == *origin))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn set_direct(&mut self, url: &str) {
        self.direct = Url::parse(url).ok().map(|u| u.origin());
    }

    /// The address the page has for its reader. `None` withholds the content address of
    /// another preview, which only its own view may name.
    pub(super) fn logical(&self, observed: &str) -> Option<String> {
        if let Some(rest) = self.served(observed) {
            let slash = if rest.starts_with('/') { "" } else { "/" };
            return path_url(&self.origin, &format!("{slash}{rest}")).map(String::from);
        }
        let content = Url::parse(&self.content).ok()?;
        let observed_url = Url::parse(observed).ok()?;
        let private = observed_url[..Position::BeforePath] == content[..Position::BeforePath]
            || observed_url
                .path()
                .strip_prefix(content.path())
                .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
            || observed_url
                .host_str()
                .is_some_and(|host| host.trim_end_matches('.').ends_with(".preview.localhost"));
        (!private).then(|| observed.to_owned())
    }

    /// Page output with every content address rewritten to the site's.
    pub(super) fn text<'a>(&self, raw: &'a str) -> std::borrow::Cow<'a, str> {
        if raw.contains(&self.content) {
            raw.replace(&self.content, &self.origin).into()
        } else {
            raw.into()
        }
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(super) fn route(expected_base: &str, comment_mode: bool, data: &Value) -> Option<Message> {
    if data.get("base")?.as_str()? != expected_base {
        return None;
    }
    match data.get("type")?.as_str()? {
        "codenomad-preview-location" => {
            let action = match data.get("action")?.as_str()? {
                "load" => HistoryAction::Load,
                "visit" => HistoryAction::Visit,
                "replace" => HistoryAction::Replace,
                "traverse" => HistoryAction::Traverse,
                _ => return None,
            };
            Some(Message::Location(
                field(data, "path", 2048)?.to_owned(),
                field(data, "entryID", 32)?.to_owned(),
                action,
            ))
        }
        "codenomad-preview-comment" if comment_mode && data.get("kind")?.as_str()? == "select" => {
            element(data.get("target")?).map(Message::Select)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_current_opaque_iframe_and_registered_session_can_publish() {
        let nav = json!({"type":"codenomad-preview-location", "base":"/previews/token", "path":"/items?q=1#top", "action":"visit", "entryID":"entry_a"});
        let selection = json!({"type":"codenomad-preview-comment", "base":"/previews/token", "kind":"select",
            "target":{"pagePath":"/items", "tagName":"button", "text":"Save", "selector":"button#save"}});
        let owner = "https://example.test";
        let url = Url::parse("https://example.test/previews/token/").unwrap();
        let scope = FrameScope::new(&url, owner).unwrap();
        assert!(scope.accepts_sender(true, "null"));
        assert!(!scope.accepts_sender(false, "null"));
        assert!(!scope.accepts_sender(true, owner));
        for data in [&nav, &selection] {
            assert!(route("/previews/other", true, data).is_none());
        }
        assert_eq!(
            route(&scope.base, false, &nav),
            Some(Message::Location(
                "/items?q=1#top".into(),
                "entry_a".into(),
                HistoryAction::Visit
            ))
        );
        assert!(route(&scope.base, false, &selection).is_none());
        assert!(matches!(
            route(&scope.base, true, &selection),
            Some(Message::Select(target)) if target.label.as_deref() == Some("Save")
        ));
    }

    #[test]
    fn only_a_separate_preview_listener_can_retain_its_origin() {
        let origin = "http://cap.preview.localhost:4999";
        let url = Url::parse(&format!("{origin}/previews/token/")).unwrap();
        let scope = FrameScope::new(&url, "http://localhost:9898").unwrap();
        assert!(scope.accepts_sender(true, origin));
        assert!(!scope.accepts_sender(false, origin));
        for other in [
            "null",
            "http://cap.preview.localhost:4998",
            "http://other.preview.localhost:4999",
        ] {
            assert!(!scope.accepts_sender(true, other));
        }
        let app = FrameScope::new(&url, origin).unwrap();
        assert!(app.accepts_sender(true, "null"));
        assert!(!app.accepts_sender(true, origin));
        for url in [
            "http://cap.preview.localhost.example/previews/token/",
            "http://a.b.preview.localhost/previews/token/",
            "http://user@cap.preview.localhost/previews/token/",
            "http://cap.preview.localhost/other/",
        ] {
            assert!(FrameScope::new(&Url::parse(url).unwrap(), origin).is_none());
        }
    }

    #[test]
    fn reported_paths_cannot_replace_the_logical_origin() {
        let base = "http://localhost:3000/";
        for path in [
            "//other.test/",
            "/\\other.test/",
            "/\t/other.test/",
            "https://other.test",
        ] {
            assert!(path_url(base, path).is_none(), "{path:?}");
        }
        assert_eq!(
            path_url(base, "/items?q=1#top").unwrap().as_str(),
            "http://localhost:3000/items?q=1#top"
        );
    }

    #[test]
    fn a_proxy_location_is_scoped_to_the_origin_and_exact_capability() {
        let current = "https://app.test/previews/token/";
        assert_eq!(
            proxy_location(current, "/items#top").as_deref(),
            Some("https://app.test/previews/token/items#top")
        );
        let site = Site::new(current, "http://localhost:3000/", "token").unwrap();
        assert_eq!(
            site.logical("https://app.test/previews/token/items#top")
                .as_deref(),
            Some("http://localhost:3000/items#top")
        );
        for observed in [
            "https://other.test/previews/token/",
            "https://app.test/previews/token-suffix/",
        ] {
            assert!(site.logical(observed).is_none());
        }
        let public = "https://other.test/previews/token-suffix/";
        assert_eq!(site.logical(public).as_deref(), Some(public));
    }

    #[test]
    fn iframe_replaces_and_traverses_history_without_adding_visits() {
        let mut entry = super::super::SessionPreview::new("http://site.test/a".into(), true);
        entry.resolved_url = "https://app.test/previews/token/a".into();
        entry.proxy_token = Some("token".into());
        assert_eq!(
            entry.record_frame_location("/b", "browser_a".into(), HistoryAction::Replace),
            Some(true)
        );
        assert!(!entry.history.can_back());
        entry.record_frame_location("/c", "browser_b".into(), HistoryAction::Visit);
        entry.record_frame_location("/b", "browser_a".into(), HistoryAction::Traverse);
        assert_eq!(entry.address.text, "http://site.test/b");
        assert_eq!(entry.resolved_url, "https://app.test/previews/token/b");
        assert!(!entry.history.can_back());
        assert_eq!(entry.history.forward(), Some("http://site.test/c"));
    }

    #[test]
    fn a_new_fragment_reported_as_popstate_still_preserves_the_previous_entry() {
        let mut entry = super::super::SessionPreview::new("http://site.test/a".into(), true);
        entry.resolved_url = "https://app.test/previews/token/a".into();
        entry.proxy_token = Some("token".into());
        entry.record_frame_location("/a#new", "fragment".into(), HistoryAction::Traverse);
        entry.record_frame_location("/a#new", "fragment".into(), HistoryAction::Visit);
        assert_eq!(entry.history.back(), Some("http://site.test/a"));
    }

    #[test]
    fn traversal_finds_the_exact_browser_entry_when_two_urls_match() {
        let mut entry = super::super::SessionPreview::new("http://site.test/a".into(), true);
        entry.resolved_url = "https://app.test/previews/token/a".into();
        entry.proxy_token = Some("token".into());
        for (path, id) in [
            ("/a", "initial"),
            ("/b", "second"),
            ("/a", "third"),
            ("/c", "fourth"),
        ] {
            entry.record_frame_location(path, id.into(), HistoryAction::Visit);
        }
        entry.record_frame_location("/a", "initial".into(), HistoryAction::Traverse);
        assert!(!entry.history.can_back());
        assert_eq!(entry.history.forward(), Some("http://site.test/b"));
    }

    #[test]
    fn the_first_frame_load_replaces_the_pending_address_even_after_redirect() {
        let mut entry = super::super::SessionPreview::new("http://localhost:3000".into(), true);
        entry.resolved_url = "https://app.test/previews/token/".into();
        entry.proxy_token = Some("token".into());
        entry.record_frame_location("/", "first".into(), HistoryAction::Load);
        assert_eq!(entry.history.current(), Some("http://localhost:3000/"));
        assert!(!entry.history.can_back());
        entry.history.await_frame();
        entry.record_frame_location("/redirected", "second".into(), HistoryAction::Load);
        assert_eq!(
            entry.history.current(),
            Some("http://localhost:3000/redirected")
        );
        assert!(!entry.history.can_back());
    }

    #[test]
    fn client_redirects_that_replace_the_document_do_not_leave_a_back_entry() {
        let mut entry = super::super::SessionPreview::new("http://site.test/start".into(), true);
        entry.resolved_url = "https://app.test/previews/token/start".into();
        entry.proxy_token = Some("token".into());
        entry.record_frame_location("/start", "first".into(), HistoryAction::Load);
        entry.record_frame_location("/home", "second".into(), HistoryAction::SameLengthLoad);
        assert_eq!(entry.history.current(), Some("http://site.test/home"));
        assert!(!entry.history.can_back());
    }

    #[test]
    fn a_new_document_at_the_same_url_keeps_its_predecessor_and_discards_the_old_branch() {
        let mut entry = super::super::SessionPreview::new("http://site.test/a".into(), true);
        entry.resolved_url = "https://app.test/previews/token/a".into();
        entry.proxy_token = Some("token".into());
        for (path, key) in [
            ("/a", "initial"),
            ("/b", "two"),
            ("/c", "three"),
            ("/d", "four"),
        ] {
            entry.record_frame_location(path, key.into(), HistoryAction::Load);
        }
        entry.record_frame_location("/b", "two".into(), HistoryAction::Traverse);
        entry.record_frame_location("/b", "post".into(), HistoryAction::Load);
        assert!(!entry.history.can_forward());
        assert_eq!(entry.history.frame_step(false), Some("two"));
    }

    #[test]
    fn replacing_an_earlier_document_preserves_the_next_entry() {
        let mut entry = super::super::SessionPreview::new("http://site.test/a".into(), true);
        entry.resolved_url = "https://app.test/previews/token/a".into();
        entry.proxy_token = Some("token".into());
        for (path, key) in [("/a", "initial"), ("/b", "two"), ("/c", "three")] {
            entry.record_frame_location(path, key.into(), HistoryAction::Load);
        }
        entry.record_frame_location("/b", "two".into(), HistoryAction::Traverse);
        entry.record_frame_location("/d", "replacement".into(), HistoryAction::SameLengthLoad);
        assert_eq!(entry.history.current(), Some("http://site.test/d"));
        assert_eq!(entry.history.frame_step(false), Some("initial"));
        assert_eq!(entry.history.frame_step(true), Some("three"));
    }

    #[test]
    fn a_focused_unedited_address_tracks_navigation_but_edits_stay_in_the_field() {
        let mut entry = super::super::SessionPreview::new("http://site.test/a".into(), true);
        entry.resolved_url = "https://app.test/previews/token/a".into();
        entry.proxy_token = Some("token".into());
        entry.address.focused = true;
        entry.record_frame_location("/b", "browser".into(), HistoryAction::Replace);
        assert_eq!(entry.address.text, "http://site.test/b");
        assert!(entry.address.focused);
        entry.address.insert("#draft");
        entry.record_frame_location("/c", "browser".into(), HistoryAction::Replace);
        assert_eq!(entry.address.text, "http://site.test/b#draft");
        assert_eq!(entry.target_url, "http://site.test/c");
    }

    #[test]
    fn a_replaced_document_cannot_publish_its_queued_selection() {
        let mut document = Document::default();
        let load = |path: &str| Message::Location(path.into(), path.into(), HistoryAction::Load);
        let selection =
            Message::Select(element(&json!({"pagePath":"/a","tagName":"button"})).unwrap());
        assert!(document.admit("first", &load("/a")));
        assert!(document.admit("first", &selection));
        assert!(document.admit("second", &load("/b")));
        assert!(!document.admit("first", &selection));
    }

    #[test]
    fn a_proxied_page_reports_its_site_and_withholds_other_content_addresses() {
        let content = "http://cap.preview.localhost:4999/previews/tok";
        let site = Site::new(
            &format!("{content}/start"),
            "http://localhost:3000/start",
            "tok",
        )
        .unwrap();
        assert_eq!(
            site.logical(&format!("{content}/a?b=1#c")).as_deref(),
            Some("http://localhost:3000/a?b=1#c")
        );
        assert_eq!(
            site.logical(content).as_deref(),
            Some("http://localhost:3000/")
        );
        // Where the page went on its own is its reader's business.
        assert_eq!(
            site.logical("https://accounts.example/login").as_deref(),
            Some("https://accounts.example/login")
        );
        for withheld in [
            "http://cap.preview.localhost:4999/previews/token/a",
            "http://cap.preview.localhost:4999/elsewhere",
            "http://old.preview.localhost:4999/previews/old/",
        ] {
            assert_eq!(site.logical(withheld), None, "{withheld}");
        }
        assert_eq!(
            site.text(&format!(r#"{{"url":"{content}/a","name":"{content}/b"}}"#)),
            r#"{"url":"http://localhost:3000/a","name":"http://localhost:3000/b"}"#
        );
    }

    #[test]
    fn an_ipv6_preview_uses_an_origin_fence_that_browsers_parse() {
        let url = Url::parse("https://[::1]:9898/previews/token/").unwrap();
        assert_eq!(
            frame_csp(&url, "/previews/token", "https://[::1]:9898"),
            Some((
                "frame-src https://*:9898/previews/token/".into(),
                Some("frame-src 'self'")
            ))
        );
        assert!(frame_csp(&url, "/previews/token", "https://elsewhere.test").is_none());
    }
}
