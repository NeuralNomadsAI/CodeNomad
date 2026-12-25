//! Low-level WebKit/Foundation helpers and observed location tracking.
use super::WKWebView;
#[cfg(target_os = "macos")]
use crate::Bounds;
use crate::{CookieSeed, ViewKind, WebViewError, WebViewEvent};
use objc2::{
    AnyThread, ClassType, msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool},
    sel,
};
#[cfg(target_os = "macos")]
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    MainThreadMarker, NSHTTPCookie, NSHTTPCookieDomain, NSHTTPCookieName, NSHTTPCookiePath,
    NSHTTPCookiePropertyKey, NSHTTPCookieSecure, NSHTTPCookieValue, NSMutableDictionary, NSString,
    NSURL, NSURLRequest, NSUUID, ns_string,
};
use objc2_web_kit::WKWebsiteDataStore;

pub(super) fn webview_url_string(web_view: &WKWebView) -> Option<String> {
    // SAFETY: `web_view` is a live main-thread `WKWebView`.
    unsafe { web_view.URL() }
        .and_then(|url| url.absoluteString())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

pub(super) fn read_history_flags(web_view: &WKWebView) -> (bool, bool) {
    // SAFETY: `web_view` is a live main-thread `WKWebView`.
    unsafe { (web_view.canGoBack(), web_view.canGoForward()) }
}

pub(super) fn build_ns_cookie(seed: &CookieSeed) -> Option<Retained<NSHTTPCookie>> {
    let name = NSString::from_str(&seed.name);
    let value = NSString::from_str(&seed.value);
    let domain = NSString::from_str(&seed.domain);
    let path = NSString::from_str(&seed.path);
    // SAFETY: `NSHTTPCookie*` constants are static Foundation keys and `NSMutableDictionary`
    // retains inserted keys and values.
    unsafe {
        let props: Retained<NSMutableDictionary<NSHTTPCookiePropertyKey, AnyObject>> =
            NSMutableDictionary::from_slices(
                &[
                    NSHTTPCookieName,
                    NSHTTPCookieValue,
                    NSHTTPCookieDomain,
                    NSHTTPCookiePath,
                ],
                &[&*name, &*value, &*domain, &*path],
            );
        if seed.secure {
            props.insert(NSHTTPCookieSecure, ns_string!("TRUE"));
        }
        if seed.http_only {
            props.insert(ns_string!("HttpOnly"), ns_string!("TRUE"));
        }
        NSHTTPCookie::cookieWithProperties(&props)
    }
}

pub(super) fn load_url_on_webview(web_view: &WKWebView, url: &str) -> Result<(), WebViewError> {
    let ns_str = NSString::from_str(url);
    let ns_url = NSURL::URLWithString(&ns_str).ok_or(WebViewError::InvalidUrl)?;
    let request = NSURLRequest::requestWithURL(&ns_url);
    // SAFETY: `web_view` is a live main-thread `WKWebView` and `request` is a valid `NSURLRequest`.
    unsafe {
        let _ = web_view.loadRequest(&request);
    }
    Ok(())
}

/// Converts top-left physical `Bounds` + display scale into AppKit logical `CGRect`,
/// respecting whether the parent `NSView` uses a flipped or bottom-left origin.
#[cfg(target_os = "macos")]
pub(super) fn appkit_frame_for_bounds(
    bounds: Bounds,
    scale: f64,
    parent_height: f64,
    is_flipped: bool,
) -> CGRect {
    let lx = f64::from(bounds.x) / scale;
    let ly = f64::from(bounds.y) / scale;
    let lw = (f64::from(bounds.width) / scale).max(1.0);
    let lh = (f64::from(bounds.height) / scale).max(1.0);
    let origin_y = if is_flipped {
        ly
    } else {
        parent_height - ly - lh
    };
    CGRect::new(CGPoint::new(lx, origin_y), CGSize::new(lw, lh))
}

fn format_uuid_bytes(bytes: [u8; 16]) -> String {
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

pub(super) fn nsuuid_from_identifier(identifier: [u8; 16]) -> Option<Retained<NSUUID>> {
    // Use `initWithUUIDString:` rather than `NSUUID::from_bytes` (`initWithUUIDBytes:`), because
    // `objc2-foundation 0.3.2` sends `[16C]` while macOS 15 reports `'*'` and debug-panics.
    let text = NSString::from_str(&format_uuid_bytes(identifier));
    NSUUID::initWithUUIDString(NSUUID::alloc(), &text)
}

pub(super) fn select_data_store(
    kind: ViewKind,
    identifier: [u8; 16],
    mtm: MainThreadMarker,
) -> Retained<WKWebsiteDataStore> {
    if kind == ViewKind::OfflineHtml {
        return unsafe { WKWebsiteDataStore::nonPersistentDataStore(mtm) };
    }
    // SAFETY: `respondsToSelector:` checks macOS 14+ / iOS 17+ `dataStoreForIdentifier:`.
    let supports_identified: bool = unsafe {
        let ok: Bool = msg_send![
            WKWebsiteDataStore::class(),
            respondsToSelector: sel!(dataStoreForIdentifier:)
        ];
        ok.as_bool()
    };
    if supports_identified && let Some(uuid) = nsuuid_from_identifier(identifier) {
        // SAFETY: Checked above that `dataStoreForIdentifier:` is available on the main thread.
        unsafe { WKWebsiteDataStore::dataStoreForIdentifier(&uuid, mtm) }
    } else if kind == ViewKind::WebPreview {
        unsafe { WKWebsiteDataStore::defaultDataStore(mtm) }
    } else {
        // Keep SideCar isolated from the default persistent store without identified stores.
        unsafe { WKWebsiteDataStore::nonPersistentDataStore(mtm) }
    }
}

#[derive(Default)]
pub(super) struct ObservedLocation {
    url: Option<String>,
    history: Option<(bool, bool)>,
}

impl ObservedLocation {
    pub(super) fn sync(
        &mut self,
        events: &mut Vec<WebViewEvent>,
        url: String,
        history: (bool, bool),
    ) {
        // Delegate callbacks may already have delivered part or all of this snapshot.
        for event in events.iter() {
            match event {
                WebViewEvent::SourceChanged(url) => self.url = Some(url.clone()),
                WebViewEvent::NavigationCompleted {
                    can_go_back,
                    can_go_forward,
                    ..
                }
                | WebViewEvent::HistoryChanged {
                    can_go_back,
                    can_go_forward,
                } => {
                    self.history = Some((*can_go_back, *can_go_forward));
                }
                _ => {}
            }
        }
        if self.url.as_ref() != Some(&url) {
            self.url = Some(url.clone());
            events.push(WebViewEvent::SourceChanged(url));
        }
        if self.history.replace(history) != Some(history) {
            events.push(WebViewEvent::HistoryChanged {
                can_go_back: history.0,
                can_go_forward: history.1,
            });
        }
    }
}
