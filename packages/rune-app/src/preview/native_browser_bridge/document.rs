//! Per-WebView document state, revision/navigation tracking, upload lifetimes, and site guards.
use codenomad_client::http::random_uuid_v4;
use codenomad_desktop_webview::PageOp;

use super::super::{WebViewEvent, native_browser_snapshot};
use super::HistoryPosition;

pub(super) const HIDDEN_REFUSAL: &str = "The hidden preview could not send input or capture the page. Show the session's Web preview and inspect the page before retrying.";

/// Chromium queues these on a view that draws no frame, and answers only once it does.
pub(super) fn requires_visible(op: &PageOp) -> bool {
    matches!(
        op,
        PageOp::Pointer(_)
            | PageOp::Wheel(_)
            | PageOp::Keyboard(_)
            | PageOp::InsertText { .. }
            | PageOp::Screenshot
    )
}

#[derive(Default)]
pub(in super::super) struct Document {
    // A coordinate-based operation retains this token from measurement to release.
    // It follows the document even when the bridge is temporarily out of State.
    pub(in super::super) geometry: std::rc::Rc<()>,
    pub(in super::super) registration: String,
    pub(in super::super) revision: u64,
    pub(in super::super) navigation: u64,
    pub(in super::super) read_token: Option<String>,
    pub(in super::super) refs: native_browser_snapshot::Refs,
    pub(in super::super) url: String,
    pub(in super::super) ready: bool,
    pub(in super::super) visible: bool,
    pub(in super::super) loading: bool,
    pub(in super::super) success: bool,
    pub(super) history: HistoryPosition,
    // Chromium File objects can read their backing paths lazily, even after navigation.
    // Keep admitted batches until the WebView closes; refuse new batches rather than evict live files.
    pub(super) uploads: Vec<tempfile::TempDir>,
    /// Set while the view shows a proxied preview: the agent reads the site's own addresses.
    pub(in super::super) site: Option<super::super::bridge::Site>,
    /// A link outside the relay stays unreadable until its origin resolves publicly.
    pub(super) off_site: bool,
}

impl Document {
    pub(in super::super) fn confirm_link(&mut self, url: &str) {
        if self.url == url
            && let Some(site) = &mut self.site
        {
            site.set_direct(url);
            self.off_site = false;
        }
    }

    pub(in super::super) fn geometry_held(&self) -> bool {
        std::rc::Rc::strong_count(&self.geometry) > 1
    }

    pub(super) fn page_op_refusal(&self, op: &PageOp) -> Option<&'static str> {
        // WebKit has none of these operations and says so itself.
        if cfg!(target_os = "windows") && !self.visible && requires_visible(op) {
            return Some(HIDDEN_REFUSAL);
        }
        (self.site.is_some() && matches!(op, PageOp::Evaluate { .. }))
            .then_some("JavaScript evaluation is not supported in proxied previews")
    }

    /// Page output as the agent may read it.
    pub(in super::super) fn text<'a>(&self, raw: &'a str) -> std::borrow::Cow<'a, str> {
        self.site.as_ref().map_or(raw.into(), |site| site.text(raw))
    }

    pub(in super::super) fn new() -> Self {
        Self {
            registration: random_uuid_v4().unwrap_or_default(),
            ..Self::default()
        }
    }

    pub(super) fn witness(&self) -> String {
        format!("{}:{}", self.registration, self.revision)
    }

    pub(super) fn observes(&self, native_url: &str) -> bool {
        match &self.site {
            Some(site) => {
                site.serves(native_url)
                    && site.logical(native_url).as_deref() == Some(self.url.as_str())
            }
            None => self.url == native_url,
        }
    }

    pub(in super::super) fn observe(&mut self, event: &WebViewEvent) {
        match event {
            WebViewEvent::Ready => self.ready = true,
            WebViewEvent::InitFailed(_) => self.ready = false,
            WebViewEvent::NavigationStarting(_) => {
                self.navigation += 1;
                self.revision += 1;
                self.read_token = None;
                self.refs = Default::default();
                self.loading = true;
                self.success = false;
            }
            WebViewEvent::SourceChanged(url) => {
                let url = match &self.site {
                    Some(site) => match site.logical(url) {
                        Some(logical) => {
                            self.off_site = !site.serves(url);
                            logical
                        }
                        // Ignore a retired page's late notification, but never confirm a
                        // navigation to an unmapped proxy with the URL we just left.
                        None if self.loading => {
                            self.off_site = true;
                            String::new()
                        }
                        None => return,
                    },
                    None => {
                        self.off_site = false;
                        url.clone()
                    }
                };
                if self.url != url {
                    self.revision += 1;
                }
                self.url = url;
            }
            WebViewEvent::NavigationCompleted {
                success,
                can_go_back,
                can_go_forward,
            } => {
                self.loading = false;
                self.success = *success;
                self.history = HistoryPosition {
                    changes: self.history.changes + 1,
                    back: *can_go_back,
                    forward: *can_go_forward,
                };
            }
            WebViewEvent::HistoryChanged {
                can_go_back,
                can_go_forward,
            } => {
                self.history.changes += 1;
                self.history.back = *can_go_back;
                self.history.forward = *can_go_forward;
            }
            _ => {}
        }
    }
}
