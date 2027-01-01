//! Per-WebView document state, revision/navigation tracking, upload lifetimes, and site guards.
use codenomad_client::{Receiver, TryRecvError, Wake, bounded, http::random_uuid_v4, previews};
use codenomad_desktop_webview::PageOp;

use super::super::{WebViewEvent, native_browser_snapshot};
use super::HistoryPosition;
use crate::platform;

#[derive(Default)]
pub(in super::super) struct Document {
    // A visual operation retains this token from measurement to release.
    // It follows the document even when the bridge is temporarily out of State.
    pub(in super::super) geometry: std::rc::Rc<()>,
    pub(super) frames: std::cell::Cell<super::frames::Demand>,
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
    /// Set for a preview of another computer: the agent reads the site's own addresses.
    pub(in super::super) site: Option<super::super::bridge::Site>,
    /// A link outside the relay stays unreadable until its origin resolves publicly.
    pub(super) off_site: bool,
    /// Under `site`, this computer loads the page itself: a confirmed public address.
    direct: bool,
    /// A window the server's page or an unconfirmed one opened: the user's for its whole life.
    #[cfg_attr(mobile, allow(dead_code))]
    pub(in super::super) user_only: bool,
    /// A child window's own link check; no receiver once it was refused.
    pub(super) link: Option<(String, Option<Receiver<bool>>)>,
}

impl Document {
    pub(in super::super) fn confirm_link(&mut self, url: &str) {
        if self.url == url
            && let Some(site) = &mut self.site
        {
            site.set_direct(url);
            self.off_site = false;
            self.direct = true;
        }
    }

    /// The server's relay serves the page, or nothing confirmed it public yet.
    pub(in super::super) fn is_proxied(&self) -> bool {
        self.site.is_some() && !self.direct
    }

    /// The view of another computer's preview last reported an address outside the relay.
    #[cfg(not(mobile))]
    pub(in super::super) fn outside_relay(&self) -> bool {
        self.off_site || self.direct
    }

    /// The next view of another grant has confirmed nothing.
    pub(in super::super) fn forget_direct(&mut self) {
        self.direct = false;
    }

    /// A child window starts under its opener's guard.
    #[cfg(not(mobile))]
    pub(in super::super) fn child(&self) -> Self {
        Self {
            // The opening gesture can also draw in its child. Give a hidden
            // controller its first frame and a real transition back to idle.
            frames: std::cell::Cell::new(super::frames::Demand::Input),
            site: self.site.clone(),
            direct: self.direct,
            user_only: self.user_only || self.is_proxied(),
            visible: true,
            ..Self::new()
        }
    }

    /// A child window has no entry in `site_links`: it verifies its own links.
    #[cfg_attr(mobile, allow(dead_code))]
    pub(in super::super) fn check_link(&mut self, wake: &Wake) {
        if self.user_only || !self.off_site || self.url.is_empty() {
            return;
        }
        if self.url.eq_ignore_ascii_case("about:blank") {
            // The opener's own blank window.
            (self.off_site, self.direct) = (false, true);
            return;
        }
        match &mut self.link {
            Some((url, answer)) if *url == self.url => {
                match answer.as_ref().map(Receiver::try_recv) {
                    Some(Ok(true)) => {
                        let url = self.url.clone();
                        self.link = None;
                        self.confirm_link(&url);
                    }
                    Some(Err(TryRecvError::Empty)) | None => {}
                    Some(_) => *answer = None,
                }
            }
            _ => {
                let (sender, answer) = bounded(1);
                let (url, wake) = (self.url.clone(), wake.clone());
                self.link = Some((url.clone(), Some(answer)));
                platform::spawn(async move {
                    if sender.send(previews::direct(&url).await).await.is_ok() {
                        wake();
                    }
                });
            }
        }
    }

    pub(super) fn checking_link(&self) -> bool {
        self.off_site && matches!(&self.link, Some((url, Some(_))) if *url == self.url)
    }

    pub(in super::super) fn geometry_held(&self) -> bool {
        std::rc::Rc::strong_count(&self.geometry) > 1
    }

    #[cfg(mobile)]
    pub(in super::super) fn needs_frames(&self) -> bool {
        self.frames.get() != super::frames::Demand::Idle
    }

    pub(super) fn page_op_refusal(&self, op: &PageOp) -> Option<&'static str> {
        (self.is_proxied() && matches!(op, PageOp::Evaluate { .. }))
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
                            self.direct = !self.off_site && site.served(url).is_none();
                            logical
                        }
                        // Ignore a retired page's late notification, but never confirm a
                        // navigation to an unmapped proxy with the URL we just left.
                        None if self.loading => {
                            self.off_site = true;
                            self.direct = false;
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
