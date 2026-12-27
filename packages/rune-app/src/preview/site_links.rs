//! A link or redirect has already loaded in the native view. Keep that document
//! for a public site. A project-network address needs the server's relay.
use super::{PreviewHost, PreviewKey, SessionPreview, session::start_proxy_preview_on};
use crate::{State, platform};
use codenomad_client::{Receiver, TryRecvError, Wake, bounded, previews};

pub(super) struct Check {
    grant: u64,
    url: String,
    result: Receiver<bool>,
}

impl Check {
    pub(super) fn start(entry: &SessionPreview, url: &str, wake: Wake) -> Self {
        let (tx, result) = bounded(1);
        let check = Self {
            grant: entry.proxy_request_id,
            url: url.into(),
            result,
        };
        let url = url.to_owned();
        platform::spawn(async move {
            if tx.send(previews::direct(&url).await).await.is_ok() {
                wake();
            }
        });
        check
    }

    fn current(&self, entry: &SessionPreview) -> bool {
        entry.open
            && !entry.loading
            && entry.proxy_request_id == self.grant
            && entry.resolved_url == self.url
            && entry.proxy_site.is_some()
    }
}

pub(super) fn poll(s: &mut State) -> bool {
    let mut ready = Vec::new();
    let preview = &mut *s.preview;
    preview.site_links.retain(|page, check| {
        if !preview
            .sessions
            .get(page)
            .is_some_and(|entry| check.current(entry))
        {
            return false;
        }
        match check.result.try_recv() {
            Err(TryRecvError::Empty) => true,
            result => {
                ready.push((page.clone(), result.unwrap_or(false)));
                false
            }
        }
    });
    let changed = !ready.is_empty();
    for (page, direct) in ready {
        finish(s, &page, direct);
    }
    changed
}

fn finish(s: &mut State, page: &PreviewKey, direct: bool) {
    let Some(entry) = s.preview.sessions.get_mut(page) else {
        return;
    };
    let url = entry.resolved_url.clone();
    if !direct {
        let backend = entry.proxy_backend.clone();
        // The native history already contains the device-local URL. Restore the
        // tab's logical history so Back skips it and cannot reissue this relay.
        #[cfg(any(target_os = "android", target_os = "ios"))]
        if s.preview.is_target(super::ViewKind::WebPreview, page) {
            s.preview.platform.close();
        }
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if let Some(host) = super::session::page_host(s, page) {
            host.close();
        }
        start_proxy_preview_on(s, page, &url, backend);
        return;
    }
    if let Some(site) = &mut entry.proxy_site {
        site.set_direct(&url);
    }
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if let Some(host) = super::session::page_host(s, page) {
        host.document_mut().confirm_link(&url);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::bridge::Site;

    #[test]
    fn a_private_answer_needs_the_relay_and_a_stale_answer_cannot_approve_a_different_page() {
        let mut s = crate::init();
        let page = PreviewKey::new("tab", "session");
        let url = "https://desk.example/app";
        let mut entry = SessionPreview::new(url.into(), true);
        entry.open = true;
        entry.resolved_url = url.into();
        entry.proxy_site = Site::new(
            "http://cap.preview.localhost/previews/token/",
            "http://localhost:3000/",
            "token",
        );
        s.preview.sessions.insert(page.clone(), entry);
        let reply = |s: &mut State, grant, direct| {
            let (tx, result) = bounded(1);
            tx.try_send(direct).unwrap();
            s.preview.site_links.insert(
                page.clone(),
                Check {
                    grant,
                    url: url.into(),
                    result,
                },
            );
            poll(s)
        };
        assert!(!reply(&mut s, 9, true));
        assert!(
            !s.preview.sessions[&page]
                .proxy_site
                .as_ref()
                .unwrap()
                .serves(url)
        );
        assert!(reply(&mut s, 0, false));
        // Without its server the preview cannot display the private destination.
        assert!(!s.preview.sessions[&page].can_navigate_resolved());
        assert!(s.preview.sessions[&page].resolved_url.is_empty());
    }
}
