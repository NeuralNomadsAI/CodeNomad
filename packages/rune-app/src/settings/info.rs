use super::{ExternalLink, Preferences};
use crate::{
    platform,
    strings::{locale, t},
};
use codenomad_client::{Receiver, Sender, bounded, settings::info::metadata};
use rune::{El, Waker, col, text};
use rune_theme_codenomad::{
    Space, TextRole, info_trigger,
    layout::{self, Layout},
    settings as chrome,
};
use serde_json::Value;
use std::{cell::RefCell, rc::Rc};

#[cfg(not(target_arch = "wasm32"))]
use platform::updater::{CheckResult, UpdateFeed, VerifiedOffer, resolve_feed};

mod diagnostics;
mod server_admin;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod update_tests;

#[cfg(all(test, not(any(target_arch = "wasm32", mobile))))]
mod connected_tests {
    use super::*;
    use crate::backend::Backend;
    use rune::{Env, Runtime};
    use serde_json::json;

    struct Harness {
        info: Info,
        prefs: Rc<RefCell<Preferences>>,
    }

    fn checked(base: &str, local: Value) -> Harness {
        let mut prefs = Preferences::default();
        prefs.backend = Some(Backend::unauthenticated(base).unwrap());
        let mut info = Info {
            simulate_install: true,
            ..Info::default()
        };
        info.fixture_meta(
            &prefs,
            json!({"localRequest": local, "updateFeed": "stable"}),
        );
        let offer = platform::updater::fixture_offer("2.0.0", UpdateFeed::Stable);
        let (send, reply) = bounded(1);
        info.updater_checked_feed = Some(offer.feed);
        info.updater_check = Some(reply);
        send.try_send(CheckResult::Available(offer)).unwrap();
        let wake: Waker = std::sync::Arc::new(|| {});
        assert!(info.poll_desktop_updater(&wake, None::<fn(_) -> _>, prefs.backend.as_ref()));
        Harness {
            info,
            prefs: Rc::new(RefCell::new(prefs)),
        }
    }

    #[test]
    fn connected_remote_info_offers_download_only() {
        for (base, local, install) in [
            ("http://127.0.0.1:9/", json!(true), true),
            ("https://remote.invalid/", json!(true), false),
            ("http://127.0.0.1:9/", json!(false), false),
            ("http://127.0.0.1:9/", json!("true"), false),
        ] {
            let mut rt = Runtime::new(
                checked(base, local.clone()),
                |s: &Harness, _| {
                    s.info.view(
                        &s.prefs,
                        &mut Vec::new(),
                        |s: &mut Harness| Some(&mut s.info),
                        None,
                    )
                },
                (1000.0, 1400.0),
                Env::new(false, 1.0),
            );
            rt.frame(0.0);
            let tree = rt.accessibility_json().to_string();
            assert!(tree.contains("2.0.0"));
            assert_eq!(
                tree.contains(t("settings.info.updates.download")),
                !install,
                "{base} localRequest={local}"
            );
            assert_eq!(
                tree.contains(t("releases.desktop.install")),
                install,
                "{base} localRequest={local}"
            );
        }
    }

    #[test]
    fn connected_remote_info_rejects_pending_install() {
        let Harness { mut info, prefs } = checked("http://127.0.0.1:9/", json!(true));
        info.install_requested = true;
        info.value.as_mut().unwrap()["localRequest"] = json!(false);
        let wake: Waker = std::sync::Arc::new(|| {});
        info.poll_desktop_updater(&wake, None::<fn(_) -> _>, prefs.borrow().backend.as_ref());
        assert!(!info.install_requested && info.updater_install.is_none());
    }
}

const FEEDS: [&str; 3] = ["stable", "preview", "alpha"];

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, PartialEq, Eq)]
enum DesktopUpdateStatus {
    Checking,
    Downloading,
    Restarting,
    Busy,
    Failed { release_url: String },
}

#[cfg(not(target_arch = "wasm32"))]
enum DesktopRelease {
    UpToDate { meta_offer_version: Option<String> },
    Available(VerifiedOffer),
}

#[derive(Default)]
pub(super) struct Info {
    owner: Option<String>,
    value: Option<Value>,
    flight: Option<(Sender<()>, Receiver<Option<Value>>)>,
    failed: bool,
    refresh: bool,
    feed_unconfirmed: bool,
    feed_picker_open: bool,
    support_open: ExternalLink,
    release_open: ExternalLink,
    diagnostics: diagnostics::Diagnostics,
    server_admin: server_admin::ServerAdmin,
    #[cfg(not(target_arch = "wasm32"))]
    updater_check: Option<Receiver<CheckResult>>,
    #[cfg(not(target_arch = "wasm32"))]
    updater_install: Option<Receiver<platform::updater::InstallProgress>>,
    #[cfg(not(target_arch = "wasm32"))]
    updater_release: Option<DesktopRelease>,
    #[cfg(not(target_arch = "wasm32"))]
    updater_status: Option<DesktopUpdateStatus>,
    #[cfg(not(target_arch = "wasm32"))]
    updater_checked_feed: Option<UpdateFeed>,
    #[cfg(not(target_arch = "wasm32"))]
    updater_trigger: bool,
    #[cfg(not(target_arch = "wasm32"))]
    install_requested: bool,
    #[cfg(all(test, not(any(target_arch = "wasm32", mobile))))]
    simulate_install: bool,
    #[cfg(mobile)]
    apk_open: Option<(String, Receiver<Result<bool, String>>)>,
    #[cfg(any(target_arch = "wasm32", mobile, test))]
    announced: [Option<&'static str>; 4],
}

impl Info {
    #[cfg(any(target_arch = "wasm32", mobile, test))]
    pub fn announce(&mut self, prefs: &Preferences, tx: &mut rune::Tx) {
        let notices = [
            self.release_open
                .failed()
                .then_some("settings.info.actions.failed"),
            prefs
                .update_feed_failed()
                .then_some("settings.info.updates.feed.saveFailed"),
            self.failed
                .then_some("settings.info.connectivity.loadFailed"),
            self.diagnostics.feedback(),
        ];
        let changed: Vec<_> = notices
            .into_iter()
            .zip(self.announced)
            .filter_map(|(next, old)| next.filter(|key| Some(*key) != old))
            .collect();
        if !changed.is_empty() {
            // Rune keeps one announcement per frame. Say new notices together.
            let message = changed
                .iter()
                .map(|key| t(key))
                .collect::<Vec<_>>()
                .join(" · ");
            if changed.iter().all(|key| key.ends_with(".copied")) {
                layout::announce_polite(tx, message);
            } else {
                layout::announce_alert(tx, &message);
            }
        }
        self.announced = notices;
    }

    pub fn close(&mut self) {
        let mut release_open = std::mem::take(&mut self.release_open);
        release_open.clear();
        let mut support_open = std::mem::take(&mut self.support_open);
        support_open.clear();
        let mut diagnostics = std::mem::take(&mut self.diagnostics);
        diagnostics.reset();
        *self = Self {
            release_open,
            support_open,
            diagnostics,
            ..Self::default()
        };
    }

    #[cfg(any(test, target_arch = "wasm32", mobile))]
    pub fn poll(&mut self, prefs: &Preferences, wake: &Waker) -> bool {
        self.poll_with_servers(
            prefs,
            super::opencode::remote::ServersSupport::Unsupported,
            wake,
        )
    }

    pub(super) fn poll_with_servers(
        &mut self,
        prefs: &Preferences,
        servers_support: super::opencode::remote::ServersSupport,
        wake: &Waker,
    ) -> bool {
        let backend = prefs.backend.as_ref().filter(|_| prefs.can_retry());
        let owner = backend.map(|backend| backend.client_id.as_str());
        let mut changed = owner != self.owner.as_deref();
        if changed {
            self.close();
            self.owner = owner.map(str::to_owned);
            self.refresh = true;
        }
        changed |= self.diagnostics.poll(backend, wake);
        let local_meta = self.current(prefs).cloned();
        changed |= self
            .server_admin
            .poll(prefs, servers_support, wake, local_meta.as_ref());
        if self.server_admin.take_local_refresh() {
            self.refresh = true;
            changed = true;
        }
        if let Some((_, reply)) = &self.flight {
            let value = match reply.try_recv() {
                Ok(value) => value,
                Err(_) if reply.is_closed() => None,
                Err(_) => return changed,
            };
            self.flight = None;
            self.failed = value.is_none();
            if let Some(value) = value {
                self.feed_unconfirmed = !has_reported_feed(&value)
                    && (value.get("updateFeed").is_some()
                        || self.feed_unconfirmed
                        || self.value.as_ref().is_some_and(has_reported_feed));
                self.value = Some(value);
            }
            changed = true;
        }
        if prefs.update_feed_pending() {
            return changed;
        }
        if let Some(backend) = backend
            && std::mem::take(&mut self.refresh)
        {
            let (cancel, cancelled) = bounded(1);
            let (out, reply) = bounded(1);
            self.flight = Some((cancel, reply));
            let (backend, wake) = (backend.clone(), wake.clone());
            platform::spawn(async move {
                if let Some(result) =
                    platform::reads::cancellable(&cancelled, metadata(&backend)).await
                    && out.send(result.ok()).await.is_ok()
                {
                    wake();
                }
            });
            changed = true;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let start_check = |feed| platform::updater::check_async(feed, wake.clone());
            // iOS installs come from outside the app: no update check or status there.
            let enabled =
                !cfg!(any(test, target_os = "ios")) && !rune_theme_codenomad::shell::is_headless();
            changed |= self.poll_desktop_updater(wake, enabled.then_some(start_check), backend);
        }
        changed
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn poll_desktop_updater(
        &mut self,
        wake: &Waker,
        start_check: Option<impl FnOnce(Option<String>) -> Receiver<CheckResult>>,
        backend: Option<&crate::backend::Backend>,
    ) -> bool {
        let meta = self.value.as_ref().unwrap_or(&Value::Null);
        let saved_feed = value_text(&meta["updateFeed"]);
        let same_feed = self.check_matches(meta);
        let mut changed = false;
        if let Some(rx) = &self.updater_check {
            let result = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(_) if rx.is_closed() => Some(CheckResult::Failed("check closed".into())),
                Err(_) => None,
            };
            if let Some(result) = result {
                self.updater_check = None;
                if same_feed && !self.failed {
                    match result {
                        CheckResult::UpToDate => {
                            self.updater_release = Some(DesktopRelease::UpToDate {
                                meta_offer_version: release_offer(meta).0.map(str::to_owned),
                            });
                            self.updater_status = None;
                        }
                        CheckResult::Available(offer) => {
                            self.updater_release = Some(DesktopRelease::Available(offer));
                            self.updater_status = None;
                        }
                        CheckResult::Busy => {
                            self.updater_status = match &self.updater_release {
                                Some(DesktopRelease::Available(offer))
                                    if offer.installable.is_some() =>
                                {
                                    None
                                }
                                _ => Some(DesktopUpdateStatus::Busy),
                            };
                        }
                        CheckResult::Failed(_) => {
                            self.updater_status = Some(DesktopUpdateStatus::Failed {
                                release_url: platform::updater::release_fallback_url(),
                            });
                        }
                    }
                }
                changed = true;
            }
        }
        if let Some(rx) = &self.updater_install {
            loop {
                match rx.try_recv() {
                    Ok(platform::updater::InstallProgress::Downloading) => {
                        self.updater_status = Some(DesktopUpdateStatus::Downloading);
                        changed = true;
                    }
                    Ok(platform::updater::InstallProgress::Restarting) => {
                        self.updater_status = Some(DesktopUpdateStatus::Restarting);
                        changed = true;
                    }
                    Ok(platform::updater::InstallProgress::OfferChanged) => {
                        self.updater_install = None;
                        self.updater_release = None;
                        self.updater_status = None;
                        self.refresh = true;
                        self.updater_trigger = true;
                        wake();
                        return true;
                    }
                    Ok(platform::updater::InstallProgress::Busy) => {
                        self.updater_install = None;
                        self.updater_status = Some(DesktopUpdateStatus::Busy);
                        changed = true;
                        break;
                    }
                    Ok(platform::updater::InstallProgress::Failed { release_url, .. }) => {
                        self.updater_install = None;
                        self.updater_status = Some(DesktopUpdateStatus::Failed { release_url });
                        changed = true;
                        break;
                    }
                    Err(_) if rx.is_closed() => {
                        self.updater_install = None;
                        if matches!(self.updater_status, Some(DesktopUpdateStatus::Restarting))
                            && !platform::updater::has_pending_install()
                        {
                            self.updater_status = None;
                        }
                        changed = true;
                        break;
                    }
                    Err(_) => break,
                }
            }
        }
        if std::mem::take(&mut self.install_requested)
            && self.updater_install.is_none()
            && self.updater_check.is_none()
            && self.flight.is_none()
            && !self.failed
            && same_feed
            && let Some(DesktopRelease::Available(offer)) = &self.updater_release
            && offer.installable.is_some()
            && self.install_ready(backend, meta)
        {
            #[cfg(all(test, not(mobile)))]
            assert!(!self.simulate_install, "attempted a real install in a test");
            self.updater_install = platform::updater::install_and_restart_async(
                offer.clone(),
                backend.cloned(),
                wake.clone(),
            );
            if self.updater_install.is_some() {
                self.updater_status = Some(DesktopUpdateStatus::Downloading);
            } else {
                self.updater_release =
                    platform::updater::known_offer(offer.feed).map(DesktopRelease::Available);
                self.updater_trigger = true;
            }
            changed = true;
        }
        if let Some(start_check) = start_check
            && self.updater_install.is_none()
            && self.updater_check.is_none()
            && self.flight.is_none()
            && !self.failed
            && !self.feed_unconfirmed
            && self.can_check_feed(meta)
            && (std::mem::take(&mut self.updater_trigger) || !same_feed)
        {
            if !same_feed {
                self.updater_release = None;
            }
            let feed = resolve_feed(saved_feed);
            if let Some(offer) = platform::updater::known_offer(feed) {
                self.updater_release = Some(DesktopRelease::Available(offer));
            }
            self.updater_checked_feed = Some(feed);
            self.updater_status = Some(DesktopUpdateStatus::Checking);
            self.updater_check = Some(start_check(saved_feed.map(str::to_owned)));
            changed = true;
        }
        changed
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn install_ready(&self, backend: Option<&crate::backend::Backend>, meta: &Value) -> bool {
        let local = meta.get("localRequest").map(|v| v.as_bool() == Some(true));
        if backend.is_some_and(|b| {
            !platform::updater::install_source_allowed(&b.base, b.client.relayed(), local)
        }) {
            return false;
        }
        #[cfg(all(test, not(mobile)))]
        if self.simulate_install {
            return true;
        }
        platform::updater::in_place_ready()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn can_check_feed(&self, meta: &Value) -> bool {
        meta.is_object() || cfg!(mobile) && self.owner.is_none()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn check_matches(&self, meta: &Value) -> bool {
        !self.feed_unconfirmed
            && self.can_check_feed(meta)
            && self.updater_checked_feed == Some(resolve_feed(value_text(&meta["updateFeed"])))
    }

    fn update_release<'a>(&'a self, meta: &'a Value) -> (Option<&'a str>, Option<String>, bool) {
        if self.feed_unconfirmed {
            return (None, None, false);
        }
        let (latest, link) = release_offer(meta);
        // A successful native check supersedes metadata. If rechecking fails, show a
        // newly reported metadata offer instead of claiming the app is still current.
        #[cfg(not(target_arch = "wasm32"))]
        if self.check_matches(meta) {
            match &self.updater_release {
                Some(DesktopRelease::UpToDate { meta_offer_version })
                    if self.updater_status.is_none()
                        || latest.is_none()
                        || latest == meta_offer_version.as_deref() =>
                {
                    return (Some(t("releases.desktop.current")), None, false);
                }
                Some(DesktopRelease::Available(offer)) => {
                    return (
                        Some(&offer.version),
                        Some(offer.download_url().to_owned()),
                        offer.installable.is_some(),
                    );
                }
                _ => {}
            }
        }
        if cfg!(mobile) {
            (None, None, false)
        } else {
            (latest, link, false)
        }
    }

    #[cfg(mobile)]
    fn check_apk_feed(&mut self, prefs: &Preferences, url: &str) -> bool {
        let Some(backend) = prefs.backend.as_ref() else {
            return false;
        };
        if self.apk_open.is_some() || prefs.update_feed_pending() {
            return true;
        }
        let Some(feed) = self.updater_checked_feed else {
            return true;
        };
        let Some(wake) = prefs
            .window_wake
            .clone()
            .or_else(|| prefs.main_wake.clone())
        else {
            return true;
        };
        let (out, reply) = bounded(1);
        self.release_open.clear();
        self.apk_open = Some((url.to_owned(), reply));
        let backend = backend.clone();
        platform::spawn(async move {
            if out
                .try_send(platform::updater::offer_feed_matches(feed, Some(&backend)).await)
                .is_ok()
            {
                wake();
            }
        });
        true
    }

    #[cfg(mobile)]
    pub(super) fn poll_apk_open<S: 'static>(
        &mut self,
        prefs: &Preferences,
        tx: &mut rune::Tx,
        access: fn(&mut S) -> Option<&mut Info>,
    ) -> bool {
        let Some((url, reply)) = self.apk_open.as_ref() else {
            return false;
        };
        let matched = match reply.try_recv() {
            Ok(result) => result.ok(),
            Err(_) if reply.is_closed() => None,
            Err(_) => return false,
        };
        let url = url.clone();
        self.apk_open = None;
        match matched {
            Some(true)
                if !prefs.update_feed_pending()
                    && self.current(prefs).is_some_and(|meta| {
                        self.update_release(meta).1.as_deref() == Some(url.as_str())
                    }) =>
            {
                self.release_open
                    .open(&url, tx, move |s| access(s).map(|i| &mut i.release_open));
            }
            Some(_) => {
                self.feed_unconfirmed = true;
                self.refresh = true;
                self.updater_trigger = true;
                tx.instant();
            }
            None => self.release_open.failed = true,
        }
        true
    }

    pub(super) fn current<'a>(&'a self, prefs: &Preferences) -> Option<&'a Value> {
        let owner = prefs.backend.as_ref().filter(|_| prefs.can_retry())?;
        if self.owner.as_deref() != Some(&owner.client_id) {
            return None;
        }
        self.value.as_ref()
    }

    #[cfg(test)]
    pub(super) fn fixture_meta(&mut self, prefs: &Preferences, value: Value) {
        self.owner = prefs.backend.as_ref().map(|b| b.client_id.clone());
        self.value = Some(value);
        self.failed = false;
        self.flight = None;
    }

    pub(super) fn change_feed(&mut self, prefs: &mut Preferences, feed: &'static str) {
        if !self.failed
            && self.flight.is_none()
            && !prefs.update_feed_pending()
            && self
                .current(prefs)
                .is_some_and(|value| value["updateFeed"] != feed)
        {
            prefs.stage_update_feed(feed);
            self.feed_unconfirmed = true;
            self.refresh = true;
        }
    }

    #[cfg(any(test, not(any(target_arch = "wasm32", mobile))))]
    pub fn dismiss_picker(&mut self) -> bool {
        self.server_admin.picker.dismiss_picker()
    }

    #[cfg(any(test, target_arch = "wasm32", mobile))]
    pub fn view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Info>,
        remote: Option<fn(&mut S)>,
    ) -> El {
        self.local_view(shared, layers, access, remote)
    }

    #[cfg(any(test, not(any(target_arch = "wasm32", mobile))))]
    pub(super) fn view_with_servers<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        servers_support: super::opencode::remote::ServersSupport,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Info>,
        edit: fn(&mut S) -> &mut Info,
        remote: Option<fn(&mut S)>,
    ) -> El {
        let prefs = shared.borrow();
        let selector =
            self.server_admin
                .picker
                .selector_view(&prefs, servers_support, shared, layers, edit);
        let body = if self.server_admin.is_local() {
            drop(prefs);
            self.local_view(shared, layers, access, remote)
        } else {
            self.server_admin.remote_view(&prefs, shared, access, edit)
        };
        if let Some(selector) = selector {
            col()
                .full_width()
                .separate(Space::Md)
                .child(selector)
                .child(body)
        } else {
            body
        }
    }

    fn local_view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Info>,
        remote: Option<fn(&mut S)>,
    ) -> El {
        let prefs = shared.borrow();
        let value = self.current(&prefs).unwrap_or(&Value::Null);
        let feed = FEEDS.iter().position(|feed| value["updateFeed"] == *feed);
        #[cfg(not(target_arch = "wasm32"))]
        let updater_busy = self.updater_check.is_some() || self.updater_install.is_some();
        #[cfg(target_arch = "wasm32")]
        let updater_busy = false;
        #[cfg(mobile)]
        let updater_busy = updater_busy || self.apk_open.is_some();
        let busy = self.flight.is_some() || prefs.update_feed_pending() || updater_busy;
        let (latest, download_link, can_install) = self.update_release(value);
        #[cfg(not(target_arch = "wasm32"))]
        let can_install = can_install && self.install_ready(prefs.backend.as_ref(), value);
        #[cfg(not(target_arch = "wasm32"))]
        let desktop_status = self
            .updater_status
            .as_ref()
            .filter(|_| self.check_matches(value) || self.updater_install.is_some());
        let version =
            value_text(&value["serverVersion"]).or_else(|| value_text(&value["ui"]["version"]));
        let ui = ui_version(value);
        let ui_source = value_text(&value["ui"]["source"]).filter(|source| *source != "missing");
        let client = platform::diagnostics::Client::snapshot();
        let mut about_rows = vec![row("settings.info.version.app", version)];
        if let Some(version) = ui {
            about_rows.push(row("settings.info.version.ui", Some(version)));
        }
        if let Some(source) = ui_source {
            about_rows.push(row("settings.info.version.uiSource", Some(source)));
        }
        about_rows.push(row("settings.info.runtime.type", Some(client.runtime)));
        about_rows.push(row("settings.info.runtime.platform", Some(client.platform)));
        about_rows.push(row(
            "settings.info.runtime.os",
            Some(&self.diagnostics.os()),
        ));
        let about = rune_theme_codenomad::card::Card::section()
            .child(chrome::card_title_with_icon(
                t("settings.section.info.title"),
                chrome::INFO_CARD_ICON,
            ))
            .child(chrome::divided_rows(about_rows))
            .build();

        let update = shared.clone();
        let mut update_actions = layout::action_row();
        let mut has_download_button = false;
        if can_install {
            #[cfg(not(target_arch = "wasm32"))]
            {
                update_actions = update_actions.child(layout::button(
                    t("releases.desktop.install"),
                    busy || self.failed,
                    move |s: &mut S| {
                        if let Some(info) = access(s) {
                            info.install_requested = true;
                            info.release_open.clear();
                        }
                    },
                ));
            }
        } else if let Some(url) = download_link {
            has_download_button = true;
            #[cfg(mobile)]
            let download_prefs = shared.clone();
            update_actions = update_actions.child(layout::button_tx(
                t(if cfg!(mobile) {
                    "settings.info.updates.downloadApk"
                } else {
                    "settings.info.updates.download"
                }),
                busy || self.failed,
                move |s: &mut S, tx| {
                    if let Some(info) = access(s) {
                        #[cfg(mobile)]
                        if info.check_apk_feed(&download_prefs.borrow(), &url) {
                            return;
                        }
                        info.release_open
                            .open(&url, tx, move |s| access(s).map(|i| &mut i.release_open));
                    }
                },
            ));
        }
        #[cfg(target_arch = "wasm32")]
        let _ = has_download_button;
        #[cfg(not(target_arch = "wasm32"))]
        if !has_download_button
            && let Some(DesktopUpdateStatus::Failed { release_url }) = desktop_status
            && !release_url.is_empty()
        {
            let fallback_url = release_url.clone();
            update_actions = update_actions.child(layout::button_tx(
                t("settings.info.updates.download"),
                busy || self.failed,
                move |s: &mut S, tx| {
                    if let Some(info) = access(s) {
                        info.release_open.open(&fallback_url, tx, move |s| {
                            access(s).map(|i| &mut i.release_open)
                        });
                    }
                },
            ));
        }
        update_actions = update_actions.child(
            layout::button(
                t("settings.info.updates.refresh"),
                busy || !prefs.can_retry() && !cfg!(mobile),
                move |s: &mut S| {
                    if let Some(info) = access(s) {
                        info.refresh = true;
                        info.release_open.clear();
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            info.updater_trigger = true;
                        }
                    }
                },
            )
            .key("info-update-refresh"),
        );
        #[cfg(not(target_arch = "wasm32"))]
        let desktop_notice = desktop_status.map(|status| match status {
            DesktopUpdateStatus::Checking => {
                text(t("releases.desktop.checking")).role("status").wrap()
            }
            DesktopUpdateStatus::Downloading => text(t("releases.desktop.downloading"))
                .role("status")
                .wrap(),
            DesktopUpdateStatus::Restarting => {
                rune_theme_codenomad::feedback::inline_status(t("releases.desktop.restarting"))
            }
            DesktopUpdateStatus::Busy => {
                rune_theme_codenomad::feedback::inline_status(t("releases.desktop.busy"))
            }
            DesktopUpdateStatus::Failed { .. } => {
                rune_theme_codenomad::feedback::inline_error(t("releases.desktop.failed"))
            }
        });
        #[cfg(target_arch = "wasm32")]
        let desktop_notice: Option<El> = None;
        let updates = rune_theme_codenomad::card::Card::section()
            .child(chrome::card_title(t("settings.info.updates.title")))
            .child(chrome::divided_rows([row(
                "settings.info.updates.latest",
                latest,
            )]))
            .child(update_actions)
            .maybe_child(desktop_notice)
            .maybe_child(self.release_open.failed().then(|| {
                rune_theme_codenomad::feedback::inline_error(t("settings.info.actions.failed"))
            }))
            .maybe_child(feed.map(|feed| {
                let feed_labels = [
                    t("settings.info.updates.feed.stable"),
                    t("settings.info.updates.feed.preview"),
                    t("settings.info.updates.feed.alpha"),
                ];
                let feed_disabled = busy || self.failed;
                let feed_info = info_trigger::link(
                    t("settings.info.updates.feed"),
                    t("settings.info.updates.feed.help"),
                    move |s: &mut S, tx| {
                        if let Some(info) = access(s) {
                            let url = format!(
                                "https://codenomad.neuralnomadsai.org/{}/updates.html#feed",
                                locale()
                            );
                            info.release_open
                                .open(&url, tx, move |s| access(s).map(|i| &mut i.release_open));
                        }
                    },
                )
                .key("info-update-feed-info");
                let feed_picker = chrome::build_stacked_picker(
                    chrome::stepping_picker(
                        "info-update-feed",
                        t("settings.info.updates.feed"),
                        &feed_labels,
                    )
                    .current(feed_labels.get(feed).copied())
                    .disabled(feed_disabled)
                    .open(self.feed_picker_open && !feed_disabled)
                    .on_toggle(move |s: &mut S| {
                        if let Some(info) = access(s) {
                            info.feed_picker_open = !info.feed_picker_open;
                        }
                    })
                    .on_close(move |s: &mut S| {
                        if let Some(info) = access(s) {
                            info.feed_picker_open = false;
                        }
                    })
                    .on_choose(move |s: &mut S, chosen, _| {
                        let Some(info) = access(s) else {
                            return;
                        };
                        info.feed_picker_open = false;
                        if let Some(index) = feed_labels.iter().position(|lbl| *lbl == chosen)
                            && let Some(&next_feed) = FEEDS.get(index)
                        {
                            let mut prefs = update.borrow_mut();
                            info.change_feed(&mut prefs, next_feed);
                        }
                    }),
                    layers,
                );
                chrome::picker_row(
                    t("settings.info.updates.feed"),
                    Some(feed_info),
                    feed_picker,
                )
            }))
            .maybe_child(prefs.update_feed_failed().then(|| {
                rune_theme_codenomad::feedback::inline_error(t(
                    "settings.info.updates.feed.saveFailed",
                ))
            }))
            .build();

        let sponsor = format!(
            "https://codenomad.neuralnomadsai.org/{}/sponsor.html",
            locale()
        );
        let support = rune_theme_codenomad::card::Card::section()
            .child(chrome::card_title(t("settings.info.support.title")))
            .maybe_child(self.support_open.failed().then(|| {
                rune_theme_codenomad::feedback::inline_error(
                    t("commands.openSponsor.failed").replace("{url}", &sponsor),
                )
            }))
            .child(layout::action_row().child(layout::button_tx(
                t("settings.info.support.open"),
                false,
                move |s: &mut S, tx| {
                    if let Some(info) = access(s) {
                        info.support_open.open(&sponsor, tx, move |s| {
                            access(s).map(|i| &mut i.support_open)
                        });
                    }
                },
            )))
            .build();

        let connectivity = rune_theme_codenomad::card::Card::section()
            .child(chrome::card_title_with_icon(
                t("settings.info.connectivity.title"),
                chrome::CONNECTIVITY_CARD_ICON,
            ))
            .maybe_child(self.failed.then(|| {
                rune_theme_codenomad::feedback::inline_error(t(
                    "settings.info.connectivity.loadFailed",
                ))
            }))
            .maybe_child(
                self.flight
                    .is_some()
                    .then(|| text(t("remoteAccess.addresses.loading")).role("status")),
            )
            .maybe_child(value.as_object().map(|_| connectivity(value)))
            .maybe_child(remote.map(|open| {
                layout::action_row().child(
                    layout::button(t("settings.nav.remote"), false, open).key("info-open-remote"),
                )
            }))
            .build();
        let server_controls = self.server_admin.controls_card(value, shared, access);
        col()
            .full_width()
            .children([about, updates, support])
            .children(server_controls)
            .child(
                self.diagnostics
                    .view(shared, access, value.as_object().is_some()),
            )
            .child(connectivity)
    }
}

fn row(label: &str, value: Option<&str>) -> El {
    chrome::info_row(t(label), value.unwrap_or("—"), value.is_none())
}

fn value_text(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| {
        !value.is_empty() && value.len() <= 4096 && !value.contains(char::is_control)
    })
}

fn ui_version(meta: &Value) -> Option<&str> {
    let version = value_text(&meta["ui"]["version"]);
    #[cfg(not(target_arch = "wasm32"))]
    let version = version
        .filter(|_| !cfg!(mobile))
        .or_else(|| Some(platform::updater::current_app_version()));
    version
}

fn has_reported_feed(meta: &Value) -> bool {
    value_text(&meta["updateFeed"]).is_some_and(|feed| FEEDS.contains(&feed))
}

fn release_offer(meta: &Value) -> (Option<&str>, Option<String>) {
    use codenomad_client::settings::info::release_link;
    let feed = value_text(&meta["updateFeed"]);
    // Never fall back to `support.latestServerVersion`, which tracks Tauri releases.
    // Only `/api/meta` offers marked `rune: true` (in `update` or `runeUpdate`) or legacy
    // `channel: "alpha"` target Rune when desktop `platform::updater` is absent.
    if !matches!(feed, Some("stable" | "preview" | "alpha")) {
        return (None, None);
    }
    let offer = if meta["update"]["rune"].as_bool() == Some(true)
        || value_text(&meta["update"]["channel"]) == Some("alpha")
    {
        &meta["update"]
    } else if meta["runeUpdate"]["rune"].as_bool() == Some(true) {
        &meta["runeUpdate"]
    } else {
        return (None, None);
    };
    let latest = value_text(&offer["version"]);
    let url = value_text(&offer["url"]).and_then(release_link);
    (latest, url)
}

#[test]
fn release_offer_handles_alpha_and_blocks_tauri_preview_and_support_fallback() {
    let url =
        "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.0-dev-20261129-fe2abf08";
    let tauri_preview = serde_json::json!({
        "updateFeed": "preview",
        "serverVersion": "0.1.0",
        "update": { "version": "1.2.0-dev-20261129-fe2abf08", "url": url },
        "latestRelease": { "version": "1.2.0-dev-20261129-fe2abf08", "url": url },
        "support": { "latestServerVersion": "1.2.0", "latestServerUrl": url },
    });
    assert_eq!(release_offer(&tauri_preview), (None, None));

    let alpha_url =
        "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v0.22.0-alpha-20261129-08f1a3ea";
    let alpha_offer = serde_json::json!({
        "updateFeed": "alpha",
        "serverVersion": "0.21.0",
        "update": {
            "version": "0.22.0-alpha-20261129-08f1a3ea",
            "channel": "alpha",
            "url": alpha_url
        },
        "support": { "latestServerVersion": "1.2.0", "latestServerUrl": url },
    });
    assert_eq!(
        release_offer(&alpha_offer),
        (
            Some("0.22.0-alpha-20261129-08f1a3ea"),
            Some(alpha_url.to_owned())
        )
    );

    let alpha_no_update = serde_json::json!({
        "updateFeed": "alpha",
        "serverVersion": "0.21.0",
        "update": null,
        "support": { "latestServerVersion": "1.2.0", "latestServerUrl": url },
    });
    assert_eq!(release_offer(&alpha_no_update), (None, None));

    let rune_stable_url = "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/rune-v1.2.1";
    let alpha_to_rune_stable = serde_json::json!({
        "updateFeed": "alpha",
        "serverVersion": "1.2.1-alpha-20261202-b4e646c6",
        "update": {
            "version": "1.2.1",
            "tag": "rune-v1.2.1",
            "channel": "stable",
            "rune": true,
            "url": rune_stable_url
        },
        "support": { "latestServerVersion": "1.2.1", "latestServerUrl": url },
    });
    assert_eq!(
        release_offer(&alpha_to_rune_stable),
        (Some("1.2.1"), Some(rune_stable_url.to_owned()))
    );

    let stable_rune_update = serde_json::json!({
        "updateFeed": "stable",
        "serverVersion": "1.2.0",
        "update": null,
        "runeUpdate": {
            "version": "1.2.1",
            "tag": "rune-v1.2.1",
            "channel": "stable",
            "rune": true,
            "url": rune_stable_url
        },
        "support": { "latestServerVersion": "1.3.0", "latestServerUrl": url },
    });
    assert_eq!(
        release_offer(&stable_rune_update),
        (Some("1.2.1"), Some(rune_stable_url.to_owned()))
    );

    let tauri_stable_offer = serde_json::json!({
        "updateFeed": "stable",
        "serverVersion": "1.2.0",
        "update": {
            "version": "1.2.1",
            "tag": "v1.2.1",
            "channel": "stable",
            "url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.1"
        },
        "support": { "latestServerVersion": "1.2.1", "latestServerUrl": url },
    });
    assert_eq!(release_offer(&tauri_stable_offer), (None, None));
}

fn connectivity(value: &Value) -> El {
    let host = value_text(&value["host"]);
    let addresses = addresses(value);
    let mut rows = vec![
        row("settings.info.server.os", server_os(value)),
        row(
            "settings.info.server.arch",
            value_text(&value["system"]["arch"]),
        ),
        row(
            "remoteAccess.sections.listeningMode.label",
            Some(t(listening_mode(value))),
        ),
        row("settings.info.connectivity.host", host),
        row(
            "settings.info.connectivity.localListener",
            value_text(&value["localUrl"]),
        ),
    ];
    if let Some(url) = value_text(&value["remoteUrl"]) {
        rows.push(row("settings.info.connectivity.remoteListener", Some(url)));
    }
    rows.push(row(
        "settings.info.server.root",
        value_text(&value["workspaceRoot"]),
    ));
    let mut block = col()
        .full_width()
        .separate(Space::Sm)
        .child(chrome::divided_rows(rows))
        .child(chrome::card_title(t(
            "remoteAccess.sections.addresses.label",
        )));
    if addresses.is_empty() {
        block = block.child(rune_theme_codenomad::feedback::empty_box(t(
            "remoteAccess.addresses.none",
        )));
    } else {
        block = block.child(chrome::divided_rows(
            addresses
                .into_iter()
                .map(|(label, url)| chrome::info_row(&label, &url, false)),
        ));
    }
    block.child(
        text(t("settings.info.connectivity.disclaimer"))
            .text_role(TextRole::Small)
            .wrap(),
    )
}

fn server_os(value: &Value) -> Option<&str> {
    value_text(&value["system"]["name"]).or_else(|| match value["system"]["platform"].as_str() {
        Some("win32") => Some("Windows"),
        Some("darwin") => Some("macOS"),
        Some("linux") => Some("Linux"),
        _ => value_text(&value["system"]["platform"]),
    })
}

fn normalize_host(host: &str) -> &str {
    host.trim().trim_matches(['[', ']'])
}

fn wildcard(host: &str) -> bool {
    normalize_host(host)
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_unspecified())
}

fn listening_mode(value: &Value) -> &'static str {
    if value["host"].as_str().is_some_and(wildcard) {
        return "settings.info.connectivity.mode.all";
    }
    match value["listeningMode"].as_str() {
        Some("all" | "specific") => "settings.info.connectivity.mode.specific",
        _ => "settings.info.connectivity.mode.local",
    }
}

fn addresses(value: &Value) -> Vec<(String, String)> {
    let Some(host) = value_text(&value["host"]) else {
        return Vec::new();
    };
    value["addresses"]
        .as_array()
        .into_iter()
        .flatten()
        .take(128)
        .filter_map(|address| {
            let ip = value_text(&address["ip"])?;
            if !wildcard(host) && !normalize_host(host).eq_ignore_ascii_case(normalize_host(ip)) {
                return None;
            }
            let family = value_text(&address["family"])?;
            let scope = match address["scope"].as_str() {
                Some("external") => "remoteAccess.address.scope.network",
                Some("internal") => "remoteAccess.address.scope.internal",
                _ => "remoteAccess.address.scope.loopback",
            };
            let url = codenomad_client::settings::info::listener_origin(value_text(
                &address["remoteUrl"],
            )?)?;
            Some((format!("{} · {}", family.to_uppercase(), t(scope)), url))
        })
        .collect()
}
