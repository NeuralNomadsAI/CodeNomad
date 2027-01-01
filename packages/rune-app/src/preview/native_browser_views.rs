//! Docked guests keep their renderer when another page occupies the preview slot.
#[cfg(not(target_arch = "wasm32"))]
use super::SessionPreview;
use super::{PlatformHost, PreviewHost, PreviewKey, ViewKind};
use crate::State;
#[cfg(not(target_arch = "wasm32"))]
use rune::Tx;
use std::collections::{HashMap, HashSet, VecDeque};

/// Background WebViews or sandboxed frames retained alongside the visible slot.
pub(super) const MAX_PARKED_VIEWS: usize = 4;

/// Parked preview hosts (`order` is LRU at front, MRU at back).
#[derive(Default)]
pub(super) struct ParkedViews {
    hosts: HashMap<PreviewKey, PlatformHost>,
    order: VecDeque<PreviewKey>,
    /// Set while `native_browser_bridge::poll` has temporarily extracted `Bridge` from `State`.
    eviction_suspended: bool,
    /// One returning guest can wait behind a full set of busy agent views.
    returned: Option<PreviewKey>,
}

impl ParkedViews {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn get(&self, page: &PreviewKey) -> Option<&PlatformHost> {
        self.hosts.get(page)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn get_mut(&mut self, page: &PreviewKey) -> Option<&mut PlatformHost> {
        self.hosts.get_mut(page)
    }

    #[cfg(test)]
    pub(super) fn contains_key(&self, page: &PreviewKey) -> bool {
        self.hosts.contains_key(page)
    }

    pub(super) fn len(&self) -> usize {
        self.hosts.len()
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(super) fn is_empty(&self) -> bool {
        self.hosts.is_empty()
    }

    pub(super) fn keys(&self) -> impl Iterator<Item = &PreviewKey> {
        self.hosts.keys()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn iter_mut(&mut self) -> impl Iterator<Item = (&PreviewKey, &mut PlatformHost)> {
        self.hosts.iter_mut()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn set_eviction_suspended(&mut self, suspended: bool) {
        self.eviction_suspended = suspended;
    }

    pub(super) fn is_eviction_suspended(&self) -> bool {
        self.eviction_suspended
    }

    pub(super) fn insert(&mut self, page: PreviewKey, host: PlatformHost) {
        self.returned = None;
        self.remove_from_order(&page);
        // Dropping any replaced PlatformHost runs PlatformHost::drop -> close() once.
        drop(self.hosts.insert(page.clone(), host));
        self.order.push_back(page);
    }

    #[cfg(all(not(mobile), not(target_arch = "wasm32")))]
    pub(super) fn redock(&mut self, page: PreviewKey, host: PlatformHost) {
        self.insert(page, host);
        if self.len() > MAX_PARKED_VIEWS {
            self.returned = self.order.back().cloned();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn touch(&mut self, page: &PreviewKey) {
        if self.hosts.contains_key(page) {
            self.remove_from_order(page);
            self.order.push_back(page.clone());
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn ensure_slot(&mut self, page: &PreviewKey) -> &mut PlatformHost {
        if !self.hosts.contains_key(page) {
            self.returned = None;
        }
        self.remove_from_order(page);
        self.order.push_back(page.clone());
        self.hosts.entry(page.clone()).or_default()
    }

    pub(super) fn remove(&mut self, page: &PreviewKey) -> Option<PlatformHost> {
        self.remove_from_order(page);
        let host = self.hosts.remove(page);
        if self.len() <= MAX_PARKED_VIEWS || self.returned.as_ref() == Some(page) {
            self.returned = None;
        }
        host
    }

    pub(super) fn close_and_remove(&mut self, page: &PreviewKey) -> bool {
        // Dropping the removed PlatformHost invokes PlatformHost::drop -> close() once.
        self.remove(page).is_some()
    }

    pub(super) fn clear(&mut self) {
        self.returned = None;
        self.order.clear();
        // Dropping each PlatformHost invokes PlatformHost::drop -> close() once.
        self.hosts.clear();
    }

    fn remove_from_order(&mut self, page: &PreviewKey) {
        if let Some(pos) = self.order.iter().position(|id| id == page) {
            self.order.remove(pos);
        }
    }

    fn evict_lru(
        &mut self,
        max_len: usize,
        is_protected: impl Fn(&PreviewKey) -> bool,
    ) -> Vec<PreviewKey> {
        let mut evicted = Vec::new();
        while self.hosts.len() > max_len {
            let Some(pos) = self
                .order
                .iter()
                .position(|id| self.returned.as_ref() != Some(id) && !is_protected(id))
            else {
                break;
            };
            let Some(page) = self.order.remove(pos) else {
                break;
            };
            // Dropping the evicted PlatformHost invokes PlatformHost::drop -> close() once.
            drop(self.hosts.remove(&page));
            evicted.push(page);
        }
        if self.len() <= max_len {
            self.returned = None;
        }
        evicted
    }

    #[cfg(test)]
    pub(super) fn order(&self) -> Vec<&str> {
        self.order.iter().map(|id| id.session.as_str()).collect()
    }
}

fn is_eviction_protected(s: &State, page: &PreviewKey) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    if s.preview
        .native_browser_bridge
        .as_ref()
        .is_some_and(|bridge| bridge.holds_page(page))
        || s.preview.native_browser_hold.has_recent_activity(page)
    {
        return true;
    }
    s.preview.proxy_flights.contains_key(page)
}

fn evict_overflow(s: &mut State, exempt: Option<&PreviewKey>) -> bool {
    if s.preview.parked.is_eviction_suspended() || s.preview.parked.len() <= MAX_PARKED_VIEWS {
        return false;
    }
    let protected: HashSet<PreviewKey> = s
        .preview
        .parked
        .keys()
        .filter(|page| exempt == Some(*page) || is_eviction_protected(s, page))
        .cloned()
        .collect();
    let evicted = s
        .preview
        .parked
        .evict_lru(MAX_PARKED_VIEWS, |page| protected.contains(page));
    if evicted.is_empty() {
        return false;
    }
    for page in evicted {
        if let Some(entry) = s.preview.sessions.get_mut(&page) {
            entry.loading = false;
            entry.native_can_back = false;
            entry.native_can_forward = false;
            entry.native_history_known = false;
        }
    }
    true
}

pub(super) fn reap(s: &mut State) -> bool {
    evict_overflow(s, None)
}

/// A claim can outlive a renderer error so the UI can still show it.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn retains_target(s: &State, page: &PreviewKey) -> bool {
    if s.preview.proxy_flights.contains_key(page) {
        return true;
    }
    #[cfg(not(mobile))]
    if let Some(detached) = s.preview.detached.as_ref().filter(|d| d.page == *page) {
        return detached.platform.is_native_active()
            || detached.waiting_for_window()
                && s.preview
                    .sessions
                    .get(page)
                    .is_some_and(SessionPreview::can_navigate_resolved);
    }
    platform(s, page).is_some_and(PlatformHost::is_native_active)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn platform<'a>(s: &'a State, page: &PreviewKey) -> Option<&'a PlatformHost> {
    if s.preview.is_target(ViewKind::WebPreview, page) {
        Some(&s.preview.platform)
    } else {
        s.preview.parked.get(page)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn platform_mut<'a>(
    s: &'a mut State,
    page: &PreviewKey,
) -> Option<&'a mut PlatformHost> {
    if s.preview.is_target(ViewKind::WebPreview, page) {
        Some(&mut s.preview.platform)
    } else {
        s.preview.parked.touch(page);
        s.preview.parked.get_mut(page)
    }
}

/// Move the host, not the page, between the visible slot and the page's parked slot.
pub(super) fn select(s: &mut State, kind: ViewKind, id: &PreviewKey) {
    if s.preview.is_target(kind, id) {
        return;
    }
    if let Some((ViewKind::WebPreview, page)) = s.preview.platform.active_key().cloned() {
        #[cfg(target_arch = "wasm32")]
        s.preview.platform.set_comment_mode(false);
        s.preview.platform.hide();
        let host = std::mem::take(&mut s.preview.platform);
        s.preview.parked.insert(page, host);
    }
    if kind == ViewKind::WebPreview
        && let Some(host) = s.preview.parked.remove(id)
    {
        s.preview.platform = host;
    }
    evict_overflow(s, None);
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn prepare(s: &mut State, page: &PreviewKey) {
    if s.preview.is_target(ViewKind::WebPreview, page) {
        let preset = s
            .preview
            .sessions
            .get(page)
            .map(|entry| entry.viewport)
            .unwrap_or_default();
        s.preview.platform.ensure_hidden_bounds(preset);
    } else {
        s.preview.parked.ensure_slot(page);
        evict_overflow(s, Some(page));
        sync(s, page);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn sync(s: &mut State, page: &PreviewKey) {
    let Some(host) = s.preview.parked.get_mut(page) else {
        return;
    };
    let Some(entry) = s
        .preview
        .sessions
        .get_mut(page)
        .filter(|entry| entry.can_navigate_resolved())
    else {
        return;
    };
    let key = (ViewKind::WebPreview, page.clone());
    if host.active_key() != Some(&key) {
        entry.native_history_known = false;
        entry.native_restore = Some(entry.history.clone());
    }
    host.ensure(
        s.preview.window.as_ref(),
        key,
        &entry.resolved_url,
        entry.restricted,
        None,
        entry.viewport,
        s.wake.clone(),
    );
    host.set_site(entry.site());
    host.ensure_hidden_bounds(entry.viewport);
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn proxy_ready(s: &mut State, page: &PreviewKey, url: &str) {
    let site = s.preview.sessions.get(page).and_then(SessionPreview::site);
    if let Some(host) = platform_mut(s, page).filter(|host| host.is_native_active()) {
        host.set_site(site);
        let _ = host.navigate(url);
    } else {
        sync(s, page);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    // Reap after main-window sync: a failed detach can briefly park the active
    // guest until that sync moves it back into the visible slot.
    let events: Vec<_> = s
        .preview
        .parked
        .iter_mut()
        .filter_map(|(id, host)| {
            let events = host.poll_events();
            (!events.is_empty()).then(|| (id.clone(), events))
        })
        .collect();
    let changed = !events.is_empty();
    for (id, events) in events {
        super::apply_session_events(s, &id, events, tx);
    }
    changed
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::{
        cell::Cell,
        rc::Rc,
        time::{Duration, Instant},
    };

    fn key(session: &str) -> PreviewKey {
        PreviewKey::new("direct", session)
    }

    fn activate(s: &mut State, session: &str, url: &str) -> Rc<Cell<usize>> {
        s.preview
            .sessions
            .entry(key(session))
            .or_insert_with(|| SessionPreview::new(url.to_owned(), false));
        select(s, ViewKind::WebPreview, &key(session));
        s.preview.platform.ensure(
            None,
            (ViewKind::WebPreview, key(session)),
            url,
            false,
            None,
            Default::default(),
            s.wake.clone(),
        );
        let closes = Rc::new(Cell::new(0));
        s.preview.platform.track_close_for_test(Rc::clone(&closes));
        closes
    }

    #[test]
    fn redock_preserves_the_returning_page_when_every_other_slot_is_busy() {
        let mut s = crate::init();
        for i in 0..MAX_PARKED_VIEWS {
            let id = format!("ses_busy_{i}");
            s.preview.parked.ensure_slot(&key(&id));
            s.preview
                .native_browser_hold
                .set_recent_activity_for_test(&id, Some(Instant::now() + Duration::from_secs(60)));
        }
        let mut returning = PlatformHost::default();
        returning.document_mut().registration = "original".into();
        s.preview.parked.redock(key("ses_return"), returning);
        reap(&mut s);
        select(&mut s, ViewKind::WebPreview, &key("ses_return"));
        assert_eq!(s.preview.platform.document().registration, "original");
        assert_eq!(s.preview.parked.len(), MAX_PARKED_VIEWS);
    }

    #[test]
    fn a_redocked_guest_returns_to_normal_eviction_when_the_cache_fits() {
        let mut parked = ParkedViews::default();
        for id in ["a", "b", "c", "d"] {
            parked.ensure_slot(&key(id));
        }
        parked.redock(key("returning"), PlatformHost::default());
        assert_eq!(
            parked.evict_lru(MAX_PARKED_VIEWS, |id| id.session != "a"),
            [key("a")]
        );
        parked.ensure_slot(&key("new"));
        assert_eq!(
            parked.evict_lru(MAX_PARKED_VIEWS, |id| matches!(
                id.session.as_str(),
                "b" | "c" | "d"
            )),
            [key("returning")]
        );
        assert!(parked.contains_key(&key("new")));
    }

    #[test]
    fn parked_views_are_bounded_by_lru_across_ten_sessions() {
        let mut s = crate::init();
        let mut close_counts = Vec::new();
        for i in 0..10 {
            let session = format!("ses_{i}");
            let url = format!("https://example.test/{i}");
            close_counts.push(activate(&mut s, &session, &url));
        }

        assert_eq!(s.preview.parked.len(), MAX_PARKED_VIEWS);
        assert_eq!(
            s.preview.parked.order(),
            vec!["ses_5", "ses_6", "ses_7", "ses_8"]
        );
        assert_eq!(
            s.preview.platform.active_key(),
            Some(&(ViewKind::WebPreview, key("ses_9")))
        );
        // Evicted sessions 0..=4 were closed cleanly; retained parked sessions 5..=8 and active 9 were not.
        for (i, count) in close_counts.iter().enumerate() {
            let expected = usize::from(i < 5);
            assert_eq!(
                count.get(),
                expected,
                "unexpected close count for ses_{i}: got {}, expected {expected}",
                count.get()
            );
        }
    }

    #[test]
    fn reactivating_parked_session_refreshes_lru_order() {
        let mut s = crate::init();
        let mut close_counts = Vec::new();
        for i in 0..5 {
            let session = format!("ses_{i}");
            let url = format!("https://example.test/{i}");
            let closes = activate(&mut s, &session, &url);
            s.preview.platform.document_mut().registration = format!("reg-{i}");
            s.preview.platform.document_mut().revision = i as u64 + 1;
            close_counts.push(closes);
        }
        // Parked: [ses_0, ses_1, ses_2, ses_3], active: ses_4.
        assert_eq!(
            s.preview.parked.order(),
            vec!["ses_0", "ses_1", "ses_2", "ses_3"]
        );

        // Reactivate oldest parked session ses_0: must restore its live document without evicting anyone.
        select(&mut s, ViewKind::WebPreview, &key("ses_0"));
        assert_eq!(s.preview.platform.document().registration, "reg-0");
        assert_eq!(s.preview.platform.document().revision, 1);
        assert_eq!(
            s.preview.parked.order(),
            vec!["ses_1", "ses_2", "ses_3", "ses_4"]
        );

        // Opening a fresh ses_5 parks ses_0 at MRU and evicts ses_1 (now LRU).
        activate(&mut s, "ses_5", "https://example.test/5");
        assert_eq!(
            s.preview.parked.order(),
            vec!["ses_2", "ses_3", "ses_4", "ses_0"]
        );
        assert_eq!(close_counts[0].get(), 0, "reactivated ses_0 must stay warm");
        assert_eq!(
            close_counts[1].get(),
            1,
            "LRU ses_1 must be evicted & closed"
        );
    }

    #[test]
    fn evicted_session_reopens_cleanly_preserving_url_and_history() {
        let mut s = crate::init();
        s.screen = crate::Screen::Chat { launcher: None };
        let mut entry = SessionPreview::new("https://example.test/page1".into(), false);
        entry.record_location("https://example.test/page2".into());
        entry.resolved_url = "https://example.test/page2".into();
        entry.loading = true;
        entry.native_history_known = true;
        entry.native_can_back = true;
        entry.open = true;
        s.preview.sessions.insert(key("direct-session"), entry);
        s.preview.shown.insert(key("direct-session"));

        let evicted_closes = activate(&mut s, "direct-session", "https://example.test/page2");
        for i in 1..=5 {
            activate(
                &mut s,
                &format!("ses_{i}"),
                &format!("https://example.test/{i}"),
            );
        }

        // direct-session was evicted and closed, but its SessionPreview URL & history remain intact.
        assert_eq!(evicted_closes.get(), 1);
        assert!(!s.preview.parked.contains_key(&key("direct-session")));
        let entry = &s.preview.sessions[&key("direct-session")];
        assert_eq!(entry.target_url, "https://example.test/page2");
        assert_eq!(entry.resolved_url, "https://example.test/page2");
        assert!(!entry.loading);
        assert!(!entry.native_history_known);
        assert!(!entry.native_can_back);
        assert!(entry.history.can_back());

        // Returning to direct-session recreates its host and seeds native_restore from saved history.
        super::super::sync(&mut s);
        assert_eq!(
            s.preview.platform.active_key(),
            Some(&(ViewKind::WebPreview, key("direct-session")))
        );
        let restored = &s.preview.sessions[&key("direct-session")];
        assert!(restored.native_restore.is_some());
        assert!(restored.can_back(true));
        assert_eq!(restored.target_url, "https://example.test/page2");
    }

    #[test]
    fn eviction_spares_automation_held_sessions_and_reaps_after_release() {
        let mut s = crate::init();
        let mut close_counts = Vec::new();
        for i in 0..5 {
            let session = format!("ses_{i}");
            let url = format!("https://example.test/{i}");
            close_counts.push(activate(&mut s, &session, &url));
        }
        // Protect the oldest parked session (ses_0) via recent automation activity.
        s.preview
            .native_browser_hold
            .set_recent_activity_for_test("ses_0", Some(Instant::now() + Duration::from_secs(60)));

        // Parking ses_4 while opening ses_5 must spare ses_0 and evict ses_1 instead.
        activate(&mut s, "ses_5", "https://example.test/5");
        assert!(s.preview.parked.contains_key(&key("ses_0")));
        assert!(!s.preview.parked.contains_key(&key("ses_1")));
        assert_eq!(close_counts[0].get(), 0);
        assert_eq!(close_counts[1].get(), 1);
        assert_eq!(
            s.preview.parked.order(),
            vec!["ses_0", "ses_2", "ses_3", "ses_4"]
        );

        // Even if all parked sessions are protected, none are evicted mid-automation.
        let future = Some(Instant::now() + Duration::from_secs(60));
        for id in ["ses_0", "ses_2", "ses_3", "ses_4", "ses_5"] {
            s.preview
                .native_browser_hold
                .set_recent_activity_for_test(id, future);
        }
        activate(&mut s, "ses_6", "https://example.test/6");
        assert_eq!(s.preview.parked.len(), MAX_PARKED_VIEWS + 1);

        // Once automation activity expires, the preview poll reaps after main-window sync.
        for id in ["ses_0", "ses_2", "ses_3", "ses_4", "ses_5"] {
            s.preview
                .native_browser_hold
                .set_recent_activity_for_test(id, None);
        }
        let mut rt = rune::Runtime::new(
            s,
            |_, _| rune::el(),
            (800.0, 600.0),
            rune::Env::new(true, 1.0),
        );
        rt.update(|s, tx| {
            assert!(super::super::poll(s, tx));
        });
        assert_eq!(rt.state.preview.parked.len(), MAX_PARKED_VIEWS);
        assert!(!rt.state.preview.parked.contains_key(&key("ses_0")));
        assert_eq!(close_counts[0].get(), 1);
    }

    #[test]
    fn prepare_remove_and_clear_keep_parked_order_consistent() {
        let mut s = crate::init();
        let mut closes = Vec::new();
        for i in 0..6 {
            let session = format!("bg_{i}");
            let url = format!("https://example.test/bg/{i}");
            s.preview
                .sessions
                .insert(key(&session), SessionPreview::new(url, false));
            prepare(&mut s, &key(&session));
            let count = Rc::new(Cell::new(0));
            s.preview
                .parked
                .get_mut(&key(&session))
                .unwrap()
                .track_close_for_test(Rc::clone(&count));
            closes.push(count);
        }
        assert_eq!(s.preview.parked.len(), MAX_PARKED_VIEWS);
        assert_eq!(s.preview.parked.order().len(), s.preview.parked.len());
        assert_eq!(
            s.preview.parked.order(),
            vec!["bg_2", "bg_3", "bg_4", "bg_5"]
        );
        assert_eq!(closes[0].get(), 1);
        assert_eq!(closes[1].get(), 1);

        // Touching via platform_mut moves bg_2 to MRU.
        assert!(platform_mut(&mut s, &key("bg_2")).is_some());
        assert_eq!(
            s.preview.parked.order(),
            vec!["bg_3", "bg_4", "bg_5", "bg_2"]
        );

        // Explicit close_and_remove closes host and leaves no phantom order entry.
        assert!(s.preview.parked.close_and_remove(&key("bg_4")));
        assert_eq!(closes[4].get(), 1);
        assert_eq!(s.preview.parked.order(), vec!["bg_3", "bg_5", "bg_2"]);

        // clear() closes all remaining hosts and empties order.
        s.preview.parked.clear();
        assert!(s.preview.parked.is_empty());
        assert!(s.preview.parked.order().is_empty());
        assert_eq!(closes[2].get(), 1);
        assert_eq!(closes[3].get(), 1);
        assert_eq!(closes[5].get(), 1);
    }

    #[test]
    fn prepare_does_not_self_evict_when_all_parked_slots_are_protected() {
        let mut s = crate::init();
        let future = Some(Instant::now() + Duration::from_secs(60));
        let mut closes = Vec::new();
        for i in 0..MAX_PARKED_VIEWS {
            let session = format!("held_{i}");
            let url = format!("https://example.test/held/{i}");
            s.preview
                .sessions
                .insert(key(&session), SessionPreview::new(url, false));
            prepare(&mut s, &key(&session));
            let count = Rc::new(Cell::new(0));
            s.preview
                .parked
                .get_mut(&key(&session))
                .unwrap()
                .track_close_for_test(Rc::clone(&count));
            closes.push(count);
            s.preview
                .native_browser_hold
                .set_recent_activity_for_test(&session, future);
        }

        // Preparing a 5th background session must exempt it from self-eviction and spare all 4 held slots.
        s.preview.sessions.insert(
            key("ses_new"),
            SessionPreview::new("https://example.test/new".into(), false),
        );
        prepare(&mut s, &key("ses_new"));
        assert!(s.preview.parked.contains_key(&key("ses_new")));
        assert_eq!(s.preview.parked.len(), MAX_PARKED_VIEWS + 1);
        for (i, count) in closes.iter().enumerate() {
            assert_eq!(count.get(), 0, "protected held_{i} must not be evicted");
        }
    }
}
